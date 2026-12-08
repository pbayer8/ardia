package com.ardia.phone

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MaterialMenuParserTest {
    @Test
    fun parsesActionsHeadingsDividersAndSubmenus() {
        val raw = listOf(
            mapOf("kind" to "heading", "label" to "Actions"),
            mapOf(
                "kind" to "action",
                "id" to "0",
                "label" to "Copy Link",
                "iconViewBox" to "0 -960 960 960",
                "iconPaths" to listOf("M0 0h10v10z"),
                "checked" to true,
            ),
            mapOf("kind" to "divider"),
            mapOf(
                "kind" to "submenu",
                "id" to "2",
                "label" to "Send to Device",
                "children" to listOf(
                    mapOf("kind" to "action", "id" to "2.0", "label" to "MacBook"),
                ),
            ),
            mapOf("kind" to "action", "id" to "3", "label" to "Delete", "destructive" to true),
        )

        val nodes = MaterialMenuParser.parse(raw)
        assertEquals(5, nodes.size)

        val groups = MaterialMenuParser.groups(nodes)
        assertEquals(2, groups.size)
        assertEquals(2, groups[0].size)
        assertEquals(2, groups[1].size)

        val copy = groups[0][1] as MaterialMenuNode.Action
        assertEquals("Copy Link", copy.label)
        assertTrue(copy.checked)
        assertEquals("0 -960 960 960", copy.icon?.viewBox)

        val submenu = groups[1][0] as MaterialMenuNode.Submenu
        assertEquals(1, submenu.children.size)

        val delete = groups[1][1] as MaterialMenuNode.Action
        assertTrue(delete.destructive)
    }

    @Test
    fun ignoresLeadingTrailingAndConsecutiveDividers() {
        val nodes = listOf(
            MaterialMenuNode.Divider,
            MaterialMenuNode.Action("0", "One", null, null, false, false, false, false),
            MaterialMenuNode.Divider,
            MaterialMenuNode.Divider,
            MaterialMenuNode.Action("1", "Two", null, null, false, false, false, false),
            MaterialMenuNode.Divider,
        )

        val groups = MaterialMenuParser.groups(nodes)
        assertEquals(2, groups.size)
        assertEquals(1, groups[0].size)
        assertEquals(1, groups[1].size)
    }

    @Test
    fun reconcilesOpenSubmenuWithUpdatedChildrenAndDropsRemovedSubmenus() {
        val updated = listOf(
            MaterialMenuNode.Submenu(
                id = "0",
                label = "Move to Space",
                icon = null,
                systemImage = null,
                disabled = false,
                children = listOf(
                    MaterialMenuNode.Action("0.0", "Work", null, null, false, false, false, false),
                    MaterialMenuNode.Action("0.1", "Personal", null, null, false, true, false, false),
                ),
            ),
        )

        val resolved = resolveSubmenuPath(updated, listOf(SubmenuKey("0", "Move to Space")))
        assertEquals(1, resolved.size)
        assertEquals(listOf("0.0", "0.1"), resolved.first().children.map { (it as MaterialMenuNode.Action).id })
        assertEquals(listOf("Work", "Personal"), resolved.first().children.map { (it as MaterialMenuNode.Action).label })

        val replaced = resolveSubmenuPath(updated, listOf(SubmenuKey("0", "Other Submenu")))
        assertTrue(replaced.isEmpty())
    }
}
