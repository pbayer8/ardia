use crate::sidebar::header::{DOWNLOADS_GAP, DOWNLOADS_SIZE, HEADER_RIGHT, INDICATOR_X};

fn downloads_room(downloads_in_header: bool) -> f32 {
    if downloads_in_header {
        DOWNLOADS_SIZE + DOWNLOADS_GAP
    } else {
        0.0
    }
}

pub fn indicator_room(sidebar_width: f32, downloads_in_header: bool) -> f32 {
    sidebar_width - INDICATOR_X - HEADER_RIGHT - downloads_room(downloads_in_header)
}

pub fn centred_indicator_room(sidebar_width: f32, downloads_in_header: bool) -> f32 {
    sidebar_width - 2.0 * (HEADER_RIGHT + downloads_room(downloads_in_header))
}

pub fn trailing_width(update_width: f32, downloads_in_header: bool) -> f32 {
    match (update_width > 0.0, downloads_in_header) {
        (true, true) => update_width + crate::sidebar::update_button::GAP + DOWNLOADS_SIZE,
        (true, false) => update_width,
        (false, true) => DOWNLOADS_SIZE,
        (false, false) => 0.0,
    }
}

pub fn centred_leading(update_width: f32, downloads_in_header: bool) -> f32 {
    HEADER_RIGHT + trailing_width(update_width, downloads_in_header)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_indicator_room_leaves_space_for_downloads_in_the_header() {
        assert_eq!(indicator_room(240.0, false), 148.0);
        assert_eq!(indicator_room(240.0, true), 112.0);
    }

    #[test]
    fn in_full_screen_the_name_centres_on_the_sidebar_at_every_width() {
        for width in [150.0, 205.0, 240.0, 320.0, 400.0, 480.0] {
            for update_width in [0.0, 24.0, 70.0] {
                for downloads in [false, true] {
                    let left = centred_leading(update_width, downloads);
                    let right = width - HEADER_RIGHT - trailing_width(update_width, downloads);
                    assert_eq!(
                        (left + right) / 2.0,
                        width / 2.0,
                        "width {width}, update {update_width}, downloads {downloads}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_centred_name_keeps_the_header_buttons_room_on_both_sides() {
        assert_eq!(centred_indicator_room(240.0, false), 224.0);
        assert_eq!(centred_indicator_room(240.0, true), 152.0);
        assert_eq!(trailing_width(0.0, true), DOWNLOADS_SIZE);
        assert_eq!(
            trailing_width(24.0, true),
            24.0 + crate::sidebar::update_button::GAP + DOWNLOADS_SIZE
        );
        assert_eq!(trailing_width(0.0, false), 0.0);
    }
}
