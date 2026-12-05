use ardia_state::groups::GroupColor;
use ardia_state::settings::FolderStyle;
use gpui::{
    AnyElement, Div, ElementId, FontWeight, Hsla, SharedString, Stateful, TextRun, Window, div,
    prelude::*,
};

use super::super::{group_list, strip_layout::*};
use super::{STRIP_MOSAIC_CELL, STRIP_MOSAIC_GAP, STRIP_MOSAIC_PAD};
use crate::look::{Look, Palette};
use crate::primitives::controls::{IconButton, tooltip};
use crate::primitives::fade_label::fade_label;
use crate::primitives::glass::GlassState;
use crate::primitives::glass_states::{GlassBacking, GlassStates, glass_layer, stateful_glass_in};
use crate::primitives::icons::{Icon, icon};
use crate::primitives::theme_bridge::hsla;
use crate::scale::{points, px};

pub(crate) fn measured_width(text: &str, size: f32, window: &Window) -> f32 {
    let mut font = window.text_style().font();
    font.weight = FontWeight::SEMIBOLD;
    let run = TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let width = window
        .text_system()
        .shape_line(text.to_owned().into(), px(size), &[run], None)
        .width;
    (points(width) * 2.0).ceil() / 2.0
}

pub(crate) struct GroupFace {
    pub name: SharedString,
    pub color: Option<GroupColor>,
    natural: Option<f32>,
}

impl GroupFace {
    pub fn new(
        name: impl Into<SharedString>,
        color: Option<GroupColor>,
        natural: Option<f32>,
    ) -> Self {
        Self {
            name: name.into(),
            color,
            natural,
        }
    }

    pub fn header_width(&self) -> f32 {
        group_chip_width(group_chip_frame(), self.natural, GROUP_TITLE_MAX)
    }

    pub fn folder_width(&self) -> f32 {
        FOLDER_PAD_LEFT
            + GROUP_ICON
            + FOLDER_TITLE_GAP
            + self.natural.unwrap_or(0.0).min(FOLDER_TITLE_MAX)
            + 4.0
            + 9.0
            + FOLDER_PAD_RIGHT
    }

    pub fn tint(&self) -> Option<Hsla> {
        group_list::group_tint(self.color).map(hsla)
    }

    fn resting(&self, p: &Palette, alpha: f32) -> Hsla {
        if let Some(tint) = self.tint() {
            tint.opacity(alpha)
        } else if self.color == Some(GroupColor::NoColor) {
            gpui::transparent_black()
        } else {
            p.pinned_resting
        }
    }

    fn stroke(&self, p: &Palette) -> Hsla {
        if self.color == Some(GroupColor::NoColor) {
            gpui::transparent_black()
        } else {
            p.pinned_resting_stroke
        }
    }

    pub fn tray(&self, width: f32, group: SharedString, p: &Palette) -> Div {
        let hover = self.tint().map_or(
            Hsla {
                a: (p.pinned_resting.a + 0.02).min(1.0),
                ..p.pinned_resting
            },
            |t| t.opacity(GROUP_TRAY_HOVER_ALPHA),
        );
        div()
            .absolute()
            .left_0()
            .top(px(ITEM_TOP))
            .w(px(width))
            .h(px(ITEM_HEIGHT))
            .rounded(px(tab_radius()))
            .border(px(CHIP_HAIRLINE))
            .border_color(self.stroke(p))
            .bg(self.resting(p, GROUP_TRAY_ALPHA))
            .group_hover(group, move |s| s.bg(hover))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn header(
        &self,
        id: impl Into<ElementId>,
        group: SharedString,
        width: f32,
        expanded: bool,
        active: bool,
        glyph: AnyElement,
        p: &Palette,
    ) -> Stateful<Div> {
        let name_width = self
            .natural
            .map_or(0.0, |n| n.min(GROUP_TITLE_MAX) + GROUP_NAME_INSET * 2.0);
        div()
            .id(id)
            .group(group)
            .absolute()
            .left_0()
            .top(px(ITEM_TOP))
            .w(px(width))
            .h(px(ITEM_HEIGHT))
            .pl(px(GROUP_CHIP_PAD_LEFT))
            .pr(px(GROUP_CHIP_PAD_RIGHT))
            .flex()
            .items_center()
            .tooltip(tooltip(
                if expanded {
                    "Collapse Group"
                } else {
                    "Expand Group"
                }
                .into(),
                p,
            ))
            .child(glyph)
            .child(
                div()
                    .ml(px(GROUP_TITLE_GAP - GROUP_NAME_INSET))
                    .w(px(name_width))
                    .px(px(GROUP_NAME_INSET))
                    .text_size(px(crate::primitives::tokens::type_size::small()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if active { p.text } else { p.text_tab })
                    .truncate()
                    .child(self.name.clone()),
            )
    }

    pub fn folder(
        &self,
        id: impl Into<ElementId>,
        active: bool,
        glyph: AnyElement,
        p: &Palette,
    ) -> Stateful<Div> {
        let ink = if active { p.text } else { p.text_tab };
        let hover = self.tint().map_or(p.tab_hover, |t| t.opacity(0.30));
        let pressed = p.tab_pressed;
        div()
            .id(id)
            .absolute()
            .left_0()
            .top(px(MID - FOLDER_HEIGHT / 2.0))
            .h(px(FOLDER_HEIGHT))
            .pl(px(FOLDER_PAD_LEFT))
            .pr(px(FOLDER_PAD_RIGHT))
            .flex()
            .items_center()
            .rounded(px(8.0))
            .border(px(CHIP_HAIRLINE))
            .border_color(self.stroke(p))
            .bg(self.resting(p, 0.22))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .tooltip(tooltip(format!("{}\nShow Folder", self.name).into(), p))
            .child(glyph)
            .child(
                div()
                    .ml(px(FOLDER_TITLE_GAP))
                    .max_w(px(FOLDER_TITLE_MAX))
                    .truncate()
                    .text_size(px(crate::primitives::tokens::type_size::small()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(self.name.clone()),
            )
            .child(
                div()
                    .ml(px(4.0))
                    .child(icon(Icon::ChevronDown, 8.0, ink.alpha(0.6))),
            )
    }
}

pub(crate) fn folder_icon(
    id: ElementId,
    open: bool,
    color: Option<GroupColor>,
    style: FolderStyle,
    look: &Look,
) -> AnyElement {
    let theme = &look.theme;
    let palette = group_list::folder_art::cached_palette(
        group_list::group_tint(color),
        look.dark,
        theme.power_up_color.unwrap_or(theme.roles.accent),
        style,
        &theme.window_tint,
    );
    group_list::folder_art(id, open, GROUP_ICON, palette).into_any_element()
}

pub(crate) fn group_divider(p: &Palette) -> Hsla {
    if p.dark {
        gpui::white().opacity(0.16)
    } else {
        gpui::black().opacity(0.12)
    }
}

pub(crate) fn header_divider(chip: f32, color: Hsla) -> Div {
    div()
        .absolute()
        .left(px(chip + 0.75))
        .top(px(MID - GROUP_DIVIDER_LENGTH / 2.0))
        .w(px(0.5))
        .h(px(GROUP_DIVIDER_LENGTH))
        .bg(color)
}

pub(crate) fn tab_title(title: SharedString, ink: Hsla, width: f32) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .ml(px(CHIP_LABEL_GAP))
        .child(fade_label(title, ink, 12.0).fade_width(title_fade(width)))
}

pub(crate) fn dock(count: usize, look: &Look, p: &Palette, backing: GlassBacking) -> Div {
    div()
        .flex_none()
        .mt(px(ITEM_TOP))
        .mr(px(DOCK_GAP - GAP))
        .w(px(dock_width(count)))
        .h(px(ITEM_HEIGHT))
        .rounded(px(tab_radius()))
        .map(|this| {
            if look.glass {
                this.relative()
                    .child(glass_layer(look, tab_radius(), GlassState::Rest, backing))
            } else {
                this.bg(p.pinned_resting)
                    .border(px(CHIP_HAIRLINE))
                    .border_color(p.pinned_resting_stroke)
            }
        })
        .flex()
        .items_center()
        .gap(px(PINNED_SPACING))
}

pub(crate) fn dock_face(
    id: impl Into<ElementId>,
    group: SharedString,
    active: bool,
    states: GlassStates,
    look: &Look,
    p: &Palette,
    backing: GlassBacking,
) -> Stateful<Div> {
    let (hover, pressed) = (p.tab_hover, p.tab_pressed);
    div()
        .id(id)
        .group(group.clone())
        .absolute()
        .left(px(PINNED_FACE_INSET))
        .top(px(PINNED_FACE_INSET))
        .w(px(PINNED_CELL - PINNED_FACE_INSET * 2.0))
        .h(px(ITEM_HEIGHT - 1.0 - PINNED_FACE_INSET * 2.0))
        .rounded(px(pinned_face_radius()))
        .flex()
        .items_center()
        .justify_center()
        .when(look.glass, |this| {
            this.child(stateful_glass_in(
                group,
                look,
                pinned_face_radius(),
                states,
                backing,
            ))
        })
        .when(!look.glass && active, |this| {
            this.bg(p.pinned_selected_fill)
        })
        .when(!look.glass && !active, |this| {
            this.hover(move |s| s.bg(hover))
                .active(move |s| s.bg(pressed))
        })
}

pub(crate) fn dock_letter(text: String, ink: Hsla) -> Div {
    div()
        .text_size(px(super::dock_letter_size()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .child(text)
}

pub(crate) fn dock_cell() -> Div {
    div()
        .flex_none()
        .relative()
        .w(px(PINNED_CELL))
        .h(px(ITEM_HEIGHT - 1.0))
}

pub(crate) fn mosaic(icons: impl Iterator<Item = AnyElement>) -> AnyElement {
    let side = STRIP_MOSAIC_PAD * 2.0 + STRIP_MOSAIC_CELL * 2.0 + STRIP_MOSAIC_GAP;
    div()
        .size(px(side))
        .p(px(STRIP_MOSAIC_PAD))
        .flex()
        .flex_wrap()
        .content_center()
        .justify_center()
        .gap(px(STRIP_MOSAIC_GAP))
        .children(
            icons
                .take(4)
                .map(|glyph| div().flex_none().size(px(STRIP_MOSAIC_CELL)).child(glyph)),
        )
        .into_any_element()
}

pub(crate) fn new_tab_button(id: impl Into<ElementId>, p: &Palette) -> IconButton {
    IconButton::new(id, Icon::Plus, p)
        .square(ITEM_HEIGHT, tab_radius())
        .glyph(NEW_TAB_ICON)
        .color(p.text_secondary)
        .disabled_color(p.text_secondary)
        .fills(p.tab_hover, p.tab_pressed)
}

pub(crate) fn overflow_button(id: impl Into<ElementId>, p: &Palette) -> IconButton {
    IconButton::new(id, Icon::ChevronDown, p)
        .square(OVERFLOW_BOX, overflow_radius())
        .glyph(OVERFLOW_GLYPH)
        .color(p.text_tertiary)
        .disabled_color(p.text_tertiary)
        .fills(p.tab_hover, p.tab_pressed)
}
