//! The in-app product mark pairs unchanged transparent artwork with a live theme plate.
use crate::ui::{Tokens, design::corner};
use gpui_kit::{Div, Image, ImageFormat, ParentElement, Pixels, Styled, div, img, rgb};
use std::sync::{Arc, OnceLock};

pub(crate) enum BrandMark {
    Caption,
    About,
}

impl BrandMark {
    pub(crate) fn render(self, extent: Pixels, tokens: Tokens) -> Div {
        static CAPTION: OnceLock<Arc<Image>> = OnceLock::new();
        static ABOUT: OnceLock<Arc<Image>> = OnceLock::new();
        let (cache, image, radius) = match self {
            Self::Caption => (
                &CAPTION,
                include_bytes!("../../../../assets/icons/app_icon_64.png").as_slice(),
                corner::SM,
            ),
            Self::About => (
                &ABOUT,
                include_bytes!("../../../../assets/icons/app_icon_128.png").as_slice(),
                corner::LG,
            ),
        };
        let image =
            cache.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, image.to_vec())));
        // The plate owns only paint, never an action or a new caption hit target.
        div()
            .size(extent)
            .flex_shrink_0()
            .rounded(radius)
            .bg(rgb(tokens.accent_soft))
            .child(img(image.clone()).size_full())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::px;

    #[test]
    fn both_in_app_marks_use_the_live_soft_accent_without_resizing() {
        for palette in [Tokens::LIGHT, Tokens::DARK] {
            let selected = palette.with_appearance(0x00a64e, false);
            assert_ne!(palette.accent_soft, selected.accent_soft);
            for (mark, extent, radius) in [
                (BrandMark::Caption, px(24.), corner::SM),
                (BrandMark::About, px(64.), corner::LG),
            ] {
                let mut actual = mark.render(extent, selected);
                let mut expected = div()
                    .size(extent)
                    .rounded(radius)
                    .bg(rgb(selected.accent_soft));
                let expected = expected.style();
                let style = actual.style();
                assert_eq!(style.size.width, expected.size.width);
                assert_eq!(style.size.height, expected.size.height);
                assert_eq!(style.corner_radii, expected.corner_radii);
                assert_eq!(style.background, expected.background);
                assert_eq!(style.flex_shrink, Some(0.));
            }
        }
    }
}
