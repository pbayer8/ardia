package com.ardia.phone

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.Configuration
import android.os.Build
import android.view.KeyEvent
import android.view.View
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.DropdownMenuGroup
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.DropdownMenuPopup
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialExpressiveTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MenuAnchorPosition
import androidx.compose.material3.MenuDefaults
import androidx.compose.material3.MenuItemShapes
import androidx.compose.material3.SelectableDropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.graphics.vector.group
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.ViewCompositionStrategy
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.PopupProperties
import com.ardia.design.ArdiaSymbols
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView

internal data class MaterialMenuIconData(val viewBox: String, val paths: List<String>)

internal sealed interface MaterialMenuNode {
    data object Divider : MaterialMenuNode

    data class Heading(val label: String) : MaterialMenuNode

    data class Action(
        val id: String,
        val label: String,
        val icon: MaterialMenuIconData?,
        val systemImage: String?,
        val destructive: Boolean,
        val checked: Boolean,
        val disabled: Boolean,
        val dot: Boolean,
    ) : MaterialMenuNode

    data class Submenu(
        val id: String,
        val label: String,
        val icon: MaterialMenuIconData?,
        val systemImage: String?,
        val disabled: Boolean,
        val children: List<MaterialMenuNode>,
    ) : MaterialMenuNode
}

internal object MaterialMenuParser {
    fun parse(raw: List<Map<String, Any?>>?): List<MaterialMenuNode> {
        if (raw.isNullOrEmpty()) return emptyList()
        return raw.mapNotNull(::parseNode)
    }

    private fun parseNode(map: Map<String, Any?>): MaterialMenuNode? {
        return when (map["kind"] as? String) {
            "divider" -> MaterialMenuNode.Divider
            "heading" -> {
                val label = map["label"] as? String ?: return null
                MaterialMenuNode.Heading(label)
            }
            "submenu" -> {
                val id = map["id"] as? String ?: return null
                val label = map["label"] as? String ?: return null
                @Suppress("UNCHECKED_CAST")
                val children = parse(map["children"] as? List<Map<String, Any?>>)
                MaterialMenuNode.Submenu(
                    id = id,
                    label = label,
                    icon = parseIcon(map),
                    systemImage = map["systemImage"] as? String,
                    disabled = map["disabled"] == true,
                    children = children,
                )
            }
            "action" -> {
                val id = map["id"] as? String ?: return null
                val label = map["label"] as? String ?: return null
                MaterialMenuNode.Action(
                    id = id,
                    label = label,
                    icon = parseIcon(map),
                    systemImage = map["systemImage"] as? String,
                    destructive = map["destructive"] == true,
                    checked = map["checked"] == true,
                    disabled = map["disabled"] == true,
                    dot = map["dot"] == true,
                )
            }
            else -> null
        }
    }

    private fun parseIcon(map: Map<String, Any?>): MaterialMenuIconData? {
        val viewBox = map["iconViewBox"] as? String ?: return null
        val rawPaths = map["iconPaths"] as? List<*> ?: return null
        val paths = rawPaths.mapNotNull { it as? String }
        if (paths.isEmpty()) return null
        return MaterialMenuIconData(viewBox = viewBox, paths = paths)
    }

    fun groups(nodes: List<MaterialMenuNode>): List<List<MaterialMenuNode>> {
        val result = mutableListOf<List<MaterialMenuNode>>()
        var current = mutableListOf<MaterialMenuNode>()
        for (node in nodes) {
            if (node is MaterialMenuNode.Divider) {
                if (current.isNotEmpty()) {
                    result += current
                    current = mutableListOf()
                }
            } else {
                current += node
            }
        }
        if (current.isNotEmpty()) result += current
        return result
    }
}

private object MaterialMenuVectorCache {
    private const val MAX_ENTRIES = 128
    private val cache = object : LinkedHashMap<MaterialMenuIconData, ImageVector>(MAX_ENTRIES, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<MaterialMenuIconData, ImageVector>?): Boolean =
            size > MAX_ENTRIES
    }

    fun vectorFor(icon: MaterialMenuIconData?, systemImage: String?): ImageVector? {
        if (icon != null) {
            synchronized(cache) {
                cache[icon]?.let { return it }
            }
            val built = buildVector(icon) ?: return systemImage?.let(ArdiaSymbols::named)
            synchronized(cache) {
                cache[icon] = built
            }
            return built
        }
        return systemImage?.let(ArdiaSymbols::named)
    }

    private fun buildVector(icon: MaterialMenuIconData): ImageVector? {
        val parts = icon.viewBox.trim().split(Regex("\\s+")).mapNotNull { it.toFloatOrNull() }
        if (parts.size != 4) return null
        val minX = parts[0]
        val minY = parts[1]
        val width = parts[2]
        val height = parts[3]
        if (width <= 0f || height <= 0f) return null
        return runCatching {
            ImageVector.Builder(
                defaultWidth = 24.dp,
                defaultHeight = 24.dp,
                viewportWidth = width,
                viewportHeight = height,
            ).apply {
                group(translationX = -minX, translationY = -minY) {
                    for (path in icon.paths) {
                        addPath(
                            pathData = addPathNodes(path),
                            fill = SolidColor(Color.Black),
                        )
                    }
                }
            }.build()
        }.getOrNull()
    }
}

@SuppressLint("ViewConstructor")
class MaterialMenuView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
    private val onItemSelect by EventDispatcher()
    private val onDismiss by EventDispatcher()

    var expandedProp: Boolean = false
    var preferAboveProp: Boolean = false
    var itemsProp: List<Map<String, Any?>> = emptyList()
    var dark: Boolean? = null
    var scheme: Map<String, String>? = null

    private var expandedState by mutableStateOf(false)
    private var preferAboveState by mutableStateOf(false)
    private var nodesState by mutableStateOf<List<MaterialMenuNode>>(emptyList())
    private var colorsState by mutableStateOf(currentColors())

    private val compose = ComposeView(context).apply {
        setViewCompositionStrategy(ViewCompositionStrategy.DisposeOnDetachedFromWindow)
        setContent {
            MaterialExpressiveMenuContent(
                scheme = colorsState,
                expanded = expandedState,
                preferAbove = preferAboveState,
                nodes = nodesState,
                onSelect = { id -> onItemSelect(mapOf("id" to id)) },
                onDismiss = { onDismiss(emptyMap()) },
            )
        }
    }

    init {
        clipChildren = false
        clipToPadding = false
        addView(compose, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
    }

    fun propsUpdated() {
        colorsState = currentColors()
        nodesState = MaterialMenuParser.parse(itemsProp)
        preferAboveState = preferAboveProp
        expandedState = expandedProp
    }

    override fun onConfigurationChanged(newConfig: Configuration?) {
        super.onConfigurationChanged(newConfig)
        colorsState = currentColors()
    }

    private fun currentColors(): ColorScheme {
        val isDark = dark ?: ((context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES)
        return MaterialScheme.colorScheme(context, isDark, scheme)
    }
}

@Composable
private fun PopupSubmenuBackHandler(enabled: Boolean, onBack: () -> Unit) {
    val view = LocalView.current
    val currentOnBack by rememberUpdatedState(onBack)
    DisposableEffect(view, enabled) {
        if (!enabled) return@DisposableEffect onDispose {}
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val dispatcher = view.findOnBackInvokedDispatcher()
            val callback = OnBackInvokedCallback { currentOnBack() }
            dispatcher?.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback)
            onDispose { dispatcher?.unregisterOnBackInvokedCallback(callback) }
        } else {
            val listener = View.OnKeyListener { _, keyCode, event ->
                if (keyCode == KeyEvent.KEYCODE_BACK && event.action == KeyEvent.ACTION_UP && !event.isCanceled) {
                    currentOnBack()
                    true
                } else {
                    false
                }
            }
            view.setOnKeyListener(listener)
            onDispose { view.setOnKeyListener(null) }
        }
    }
}

internal data class SubmenuKey(val id: String, val label: String)

internal fun resolveSubmenuPath(nodes: List<MaterialMenuNode>, keys: List<SubmenuKey>): List<MaterialMenuNode.Submenu> {
    val resolved = mutableListOf<MaterialMenuNode.Submenu>()
    var current = nodes
    for (key in keys) {
        val match = current.firstOrNull { it is MaterialMenuNode.Submenu && it.id == key.id && it.label == key.label } as? MaterialMenuNode.Submenu ?: break
        resolved += match
        current = match.children
    }
    return resolved
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun MaterialExpressiveMenuContent(
    scheme: ColorScheme,
    expanded: Boolean,
    preferAbove: Boolean,
    nodes: List<MaterialMenuNode>,
    onSelect: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var pageKeys by remember { mutableStateOf<List<SubmenuKey>>(emptyList()) }
    val scrollStates = remember(expanded) { mutableMapOf<List<SubmenuKey>, ScrollState>() }
    val resolvedPages = remember(nodes, pageKeys) { resolveSubmenuPath(nodes, pageKeys) }
    val activeKeys = remember(resolvedPages) { resolvedPages.map { SubmenuKey(it.id, it.label) } }
    LaunchedEffect(expanded, activeKeys, pageKeys) {
        if (!expanded) {
            pageKeys = emptyList()
        } else if (activeKeys != pageKeys) {
            pageKeys = activeKeys
        }
    }
    val page = resolvedPages.lastOrNull()
    val currentNodes = page?.children ?: nodes
    val rawGroups = remember(currentNodes) { MaterialMenuParser.groups(currentNodes) }
    val groups = if (page != null && rawGroups.isEmpty()) listOf(emptyList()) else rawGroups
    val scrollState = remember(expanded, activeKeys) { scrollStates.getOrPut(activeKeys) { ScrollState(0) } }
    val maxMenuHeight = (LocalConfiguration.current.screenHeightDp.dp - 96.dp).coerceAtLeast(160.dp)

    MaterialExpressiveTheme(colorScheme = scheme) {
        Box(modifier = Modifier.fillMaxSize()) {
            val positionProvider = MenuDefaults.rememberDropdownMenuPopupPositionProvider(
                dropdownMenuAnchorPosition = if (preferAbove) MenuAnchorPosition.Above else MenuAnchorPosition.Below,
            )
            DropdownMenuPopup(
                expanded = expanded,
                onDismissRequest = {
                    pageKeys = emptyList()
                    onDismiss()
                },
                popupPositionProvider = positionProvider,
                properties = PopupProperties(
                    focusable = true,
                    dismissOnBackPress = page == null,
                    dismissOnClickOutside = true,
                ),
            ) {
                PopupSubmenuBackHandler(enabled = page != null) {
                    scrollStates.remove(activeKeys)
                    pageKeys = activeKeys.dropLast(1)
                }
                val colorScheme = MaterialTheme.colorScheme
                val destructiveColors = MenuDefaults.itemColors(
                    textColor = colorScheme.error,
                    leadingIconColor = colorScheme.error,
                    trailingIconColor = colorScheme.error,
                )
                val destructiveSelectableColors = MenuDefaults.selectableItemColors(
                    textColor = colorScheme.error,
                    leadingIconColor = colorScheme.error,
                    trailingContentColor = colorScheme.error,
                    selectedTextColor = colorScheme.error,
                    selectedLeadingIconColor = colorScheme.error,
                    selectedTrailingContentColor = colorScheme.error,
                )
                Column(
                    modifier = Modifier
                        .heightIn(max = maxMenuHeight)
                        .verticalScroll(scrollState)
                        .padding(vertical = 8.dp),
                ) {
                    groups.forEachIndexed { groupIndex, group ->
                        if (groupIndex > 0) {
                            Spacer(modifier = Modifier.height(MenuDefaults.GroupSpacing))
                        }
                        val backPage = if (groupIndex == 0) page else null
                        val actionableCount = ((if (backPage != null) 1 else 0) + group.count { it !is MaterialMenuNode.Heading }).coerceAtLeast(1)
                        DropdownMenuGroup(
                            shapes = MenuDefaults.groupShape(groupIndex, groups.size),
                        ) {
                            var rowIndex = 0
                            if (backPage != null) {
                                DropdownMenuItem(
                                    modifier = Modifier.semantics { contentDescription = "Back, ${backPage.label}" },
                                    onClick = {
                                        scrollStates.remove(activeKeys)
                                        pageKeys = activeKeys.dropLast(1)
                                    },
                                    text = { Text(text = backPage.label, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                    shape = menuItemShapes(groupIndex, groups.size, rowIndex, actionableCount).shape,
                                    leadingIcon = {
                                        Icon(
                                            imageVector = ArdiaSymbols.chevronLeft,
                                            contentDescription = null,
                                            modifier = Modifier.size(MenuDefaults.LeadingIconSize),
                                        )
                                    },
                                )
                                rowIndex += 1
                            }
                            for (node in group) {
                                when (node) {
                                    is MaterialMenuNode.Heading -> {
                                        MenuDefaults.DropdownMenuGroupLabel {
                                            Text(text = node.label, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        }
                                    }
                                    is MaterialMenuNode.Submenu -> {
                                        val shapes = menuItemShapes(groupIndex, groups.size, rowIndex, actionableCount)
                                        val leading = MaterialMenuVectorCache.vectorFor(node.icon, node.systemImage)
                                        DropdownMenuItem(
                                            onClick = { pageKeys = activeKeys + SubmenuKey(node.id, node.label) },
                                            text = { Text(text = node.label, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                            shape = shapes.shape,
                                            enabled = !node.disabled,
                                            leadingIcon = leading?.let { vector ->
                                                {
                                                    Icon(
                                                        imageVector = vector,
                                                        contentDescription = null,
                                                        modifier = Modifier.size(MenuDefaults.LeadingIconSize),
                                                    )
                                                }
                                            },
                                            trailingContent = {
                                                Icon(
                                                    imageVector = ArdiaSymbols.chevronRight,
                                                    contentDescription = null,
                                                    modifier = Modifier.size(MenuDefaults.TrailingIconSize),
                                                )
                                            },
                                        )
                                        rowIndex += 1
                                    }
                                    is MaterialMenuNode.Action -> {
                                        val shapes = menuItemShapes(groupIndex, groups.size, rowIndex, actionableCount)
                                        val leading = MaterialMenuVectorCache.vectorFor(node.icon, node.systemImage)
                                        val leadingSlot: (@Composable () -> Unit)? = leading?.let { vector ->
                                            {
                                                Icon(
                                                    imageVector = vector,
                                                    contentDescription = null,
                                                    modifier = Modifier.size(MenuDefaults.LeadingIconSize),
                                                )
                                            }
                                        }
                                        val dotSlot: (@Composable () -> Unit)? = if (node.dot) {
                                            {
                                                Box(
                                                    modifier = Modifier
                                                        .size(6.dp)
                                                        .background(colorScheme.primary, CircleShape),
                                                )
                                            }
                                        } else {
                                            null
                                        }
                                        if (node.checked) {
                                            SelectableDropdownMenuItem(
                                                selected = true,
                                                onClick = { onSelect(node.id) },
                                                text = { Text(text = node.label, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                                shapes = shapes,
                                                enabled = !node.disabled,
                                                colors = if (node.destructive) destructiveSelectableColors else MenuDefaults.selectableItemColors(),
                                                leadingIcon = leadingSlot,
                                                selectedLeadingIcon = leadingSlot,
                                                trailingContent = {
                                                    if (dotSlot != null) {
                                                        Row(
                                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                                            verticalAlignment = Alignment.CenterVertically,
                                                        ) {
                                                            dotSlot()
                                                            Icon(
                                                                imageVector = ArdiaSymbols.checkmark,
                                                                contentDescription = null,
                                                                modifier = Modifier.size(MenuDefaults.TrailingIconSize),
                                                            )
                                                        }
                                                    } else {
                                                        Icon(
                                                            imageVector = ArdiaSymbols.checkmark,
                                                            contentDescription = null,
                                                            modifier = Modifier.size(MenuDefaults.TrailingIconSize),
                                                        )
                                                    }
                                                },
                                            )
                                        } else {
                                            DropdownMenuItem(
                                                onClick = { onSelect(node.id) },
                                                text = { Text(text = node.label, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                                shape = shapes.shape,
                                                enabled = !node.disabled,
                                                colors = if (node.destructive) destructiveColors else MenuDefaults.itemColors(),
                                                leadingIcon = leadingSlot,
                                                trailingContent = dotSlot,
                                            )
                                        }
                                        rowIndex += 1
                                    }
                                    MaterialMenuNode.Divider -> Unit
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun menuItemShapes(groupIndex: Int, groupCount: Int, rowIndex: Int, rowCount: Int): MenuItemShapes {
    val outer = MaterialTheme.shapes.medium
    val inner = MaterialTheme.shapes.extraSmall
    val roundTop = groupIndex == 0 && rowIndex == 0
    val roundBottom = groupIndex == groupCount - 1 && rowIndex == rowCount - 1
    val shape = RoundedCornerShape(
        topStart = if (roundTop) outer.topStart else inner.topStart,
        topEnd = if (roundTop) outer.topEnd else inner.topEnd,
        bottomEnd = if (roundBottom) outer.bottomEnd else inner.bottomEnd,
        bottomStart = if (roundBottom) outer.bottomStart else inner.bottomStart,
    )
    return MenuDefaults.itemShapes(
        shape = shape,
        selectedShape = MenuDefaults.selectedItemShape,
    )
}
