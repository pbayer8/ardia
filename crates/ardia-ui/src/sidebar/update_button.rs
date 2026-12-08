use std::time::Duration;

use crate::scale::px;
use ardia_theme::SelectedTabGlow;
use gpui::{
    Animation, AnimationExt, AnyElement, FontWeight, IntoElement, MouseButton, ParentElement,
    SharedString, Styled, div, prelude::*,
};

use crate::host::PendingUpdate;
use crate::primitives::a11y::Accessible;
use crate::primitives::controls::tooltip;
use crate::primitives::icons::{Icon, icon};
use crate::primitives::outer_glow::outer_glow;
use crate::sidebar::row_look;
use crate::window::chrome::Chrome;

pub const HEIGHT: f32 = 28.0;
pub const PAD_X: f32 = 11.0;
pub const LABEL: &str = "Update";
pub const LABEL_SIZE: f32 = 12.0;
pub const GAP: f32 = 4.0;
pub const APPEAR: Duration = Duration::from_millis(240);

pub const GLYPH: f32 = 13.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Label,
    Icon,
}

pub fn fit_for(room: f32, label_slot: f32, keep: f32) -> Fit {
    if room - label_slot >= keep {
        Fit::Label
    } else {
        Fit::Icon
    }
}

pub fn width(c: &Chrome, fit: Fit) -> f32 {
    pending(c).map_or(0.0, |_| match fit {
        Fit::Label => label_width(c) + 2.0 * PAD_X,
        Fit::Icon => HEIGHT,
    })
}

pub fn slot(c: &Chrome, fit: Fit) -> f32 {
    let shown = width(c, fit);
    if shown > 0.0 { shown + GAP } else { 0.0 }
}

fn label_width(c: &Chrome) -> f32 {
    c.points(LABEL_SIZE) * 3.5
}

pub fn pending(c: &Chrome) -> Option<PendingUpdate> {
    c.host.pending_update()
}

pub fn tip(update: &PendingUpdate) -> String {
    if update.downloaded {
        format!("Relaunch to update to {}", update.version)
    } else {
        format!("Update to {}", update.version)
    }
}

pub fn appear_level(delta: f32) -> f32 {
    let t = delta.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

pub fn update_button(c: &Chrome, fit: Fit) -> Option<AnyElement> {
    let update = pending(c)?;
    let p = c.p;
    let radius = row_look::chrome_radius();
    let glow = row_look::glow_shadows(c.look.theme.selected_tab_glow(SelectedTabGlow::Full));
    let hairline = row_look::Hairline {
        top: p.tab_selected_border,
        bottom: p.tab_selected_border_bottom,
        width: ardia_theme::layout::sidebar::ROW_SELECTED_HAIRLINE,
    };
    let host = c.host.clone();
    let key = SharedString::from(format!("update-button-appear:{}", update.version));
    Some(
        div()
            .id("update-button")
            .debug_selector(|| "update-button".into())
            .a11y_button(tip(&update))
            .flex_none()
            .relative()
            .h(px(HEIGHT))
            .when(fit == Fit::Label, |this| this.px(px(PAD_X)))
            .when(fit == Fit::Icon, |this| this.w(px(HEIGHT)))
            .rounded(px(radius))
            .bg(p.tab_selected)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(crate::sidebar::tab_row::row_hairline(hairline))
            .child(outer_glow(px(radius), glow))
            .when(fit == Fit::Label, |this| {
                this.child(
                    div()
                        .text_size(px(c.points(LABEL_SIZE)))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_selected)
                        .whitespace_nowrap()
                        .child(LABEL),
                )
            })
            .when(fit == Fit::Icon, |this| {
                this.child(icon(Icon::ArrowUp, GLYPH, p.text_selected))
            })
            .active(|style| style.opacity(0.78))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, _| host.update_command(crate::host::UpdateCommand::Install))
            .tooltip(tooltip(SharedString::from(tip(&update)), c.p))
            .with_animation(
                gpui::ElementId::Name(key),
                Animation::new(APPEAR),
                |button, delta| button.opacity(appear_level(delta)),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tip_says_what_a_click_does() {
        let ready = PendingUpdate {
            version: "0.2.51 Nightly 2".into(),
            downloaded: true,
        };
        assert_eq!(tip(&ready), "Relaunch to update to 0.2.51 Nightly 2");
        let found = PendingUpdate {
            downloaded: false,
            ..ready
        };
        assert_eq!(tip(&found), "Update to 0.2.51 Nightly 2");
    }

    #[test]
    fn the_label_gives_way_to_an_icon_when_the_room_runs_out() {
        assert_eq!(fit_for(200.0, 70.0, 32.0), Fit::Label);
        assert_eq!(fit_for(102.0, 70.0, 32.0), Fit::Label);
        assert_eq!(fit_for(101.0, 70.0, 32.0), Fit::Icon);
        assert_eq!(fit_for(32.0, 70.0, 0.0), Fit::Icon);
    }

    #[test]
    fn the_button_fades_in_once_with_no_overshoot() {
        let levels: Vec<f32> = (0..=20).map(|i| appear_level(i as f32 / 20.0)).collect();
        assert_eq!(levels.first(), Some(&0.0));
        assert_eq!(levels.last(), Some(&1.0));
        assert!(levels.windows(2).all(|w| w[1] >= w[0]));
        assert!(levels.iter().all(|level| (0.0..=1.0).contains(level)));
        assert_eq!(appear_level(7.0), 1.0);
    }
}
