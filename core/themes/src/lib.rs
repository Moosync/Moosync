pub mod error;
pub mod remote;
pub mod themes;

#[cfg(test)]
mod error_test;
#[cfg(test)]
mod lib_test_smoke;
#[cfg(test)]
mod remote_test;
#[cfg(test)]
mod themes_test;

use themes_proto::moosync::types::{ThemeDetails, ThemeItem};

pub trait ThemeExt {
    fn get_theme_item_or_default(&self) -> ThemeItem;
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
theme_macro::generate_theme_impl!("ui/slint/src/constants.slint");
#[cfg(any(target_os = "android", target_os = "ios"))]
theme_macro::generate_theme_impl!("ui/slint/src/constants_mobile.slint");

impl ThemeExt for ThemeDetails {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_theme_item_or_default(&self) -> ThemeItem {
        self.theme.clone().unwrap_or_else(get_default_theme_item)
    }
}
