#[macro_export]
macro_rules! slint_cb {
    (trace, $global:expr, $method:ident, clone [$($cap:ident),+ $(,)?], $($rest:tt)+) => {{
        $(let $cap = $cap.clone();)+
        $crate::slint_cb!(trace, $global, $method, $($rest)+)
    }};
    ($global:expr, $method:ident, clone [$($cap:ident),+ $(,)?], $($rest:tt)+) => {{
        $(let $cap = $cap.clone();)+
        $crate::slint_cb!($global, $method, $($rest)+)
    }};
    ($global:expr, $method:ident, move || $body:expr) => {
        $global.$method(move || {
            let _span = tracing::debug_span!(concat!("slint_", stringify!($method))).entered();
            $body
        })
    };
    ($global:expr, $method:ident, || $body:expr) => {
        $global.$method(|| {
            let _span = tracing::debug_span!(concat!("slint_", stringify!($method))).entered();
            $body
        })
    };
    ($global:expr, $method:ident, move |$($arg:ident),+ $(,)?| $body:expr) => {
        $global.$method(move |$($arg),+| {
            let _span = tracing::debug_span!(concat!("slint_", stringify!($method))).entered();
            $body
        })
    };
    ($global:expr, $method:ident, |$($arg:ident),+ $(,)?| $body:expr) => {
        $global.$method(|$($arg),+| {
            let _span = tracing::debug_span!(concat!("slint_", stringify!($method))).entered();
            $body
        })
    };
    (trace, $global:expr, $method:ident, move || $body:expr) => {
        $global.$method(move || {
            let _span = tracing::trace_span!(concat!("slint_", stringify!($method))).entered();
            $body
        })
    };
    (trace, $global:expr, $method:ident, || $body:expr) => {
        $global.$method(|| {
            let _span = tracing::trace_span!(concat!("slint_", stringify!($method))).entered();
            $body
        })
    };
    (trace, $global:expr, $method:ident, move |$($arg:ident),+ $(,)?| $body:expr) => {
        $global.$method(move |$($arg),+| {
            let _span = tracing::trace_span!(concat!("slint_", stringify!($method))).entered();
            $body
        })
    };
    (trace, $global:expr, $method:ident, |$($arg:ident),+ $(,)?| $body:expr) => {
        $global.$method(|$($arg),+| {
            let _span = tracing::trace_span!(concat!("slint_", stringify!($method))).entered();
            $body
        })
    };
}

#[cfg(target_os = "android")]
pub mod android;
pub mod autostart;
pub mod context_menu;
pub mod entity_content;
pub mod entity_list;
pub mod filter_sort;
pub mod image;
pub mod lazy_model;
pub mod lyrics;
pub mod models;
pub mod navigation;
pub mod parsers;
pub mod queue;
pub mod selection;
pub mod validation;

pub use autostart::*;
pub use context_menu::*;
pub use entity_content::*;
pub use entity_list::*;
pub use filter_sort::*;
pub use image::*;
pub use lazy_model::*;
pub use lyrics::*;
pub use models::*;
pub use parsers::*;
pub use queue::*;
pub use selection::*;
pub use validation::*;

#[cfg(all(test, target_os = "android"))]
mod android_test;
#[cfg(test)]
mod autostart_test;
#[cfg(test)]
mod context_menu_test;
#[cfg(test)]
mod entity_content_test;
#[cfg(test)]
mod entity_list_test;
#[cfg(test)]
mod filter_sort_test;
#[cfg(test)]
mod image_test;
#[cfg(test)]
mod lazy_model_test;
#[cfg(test)]
mod lyrics_test;
#[cfg(test)]
mod models_test;
#[cfg(test)]
mod navigation_test;
#[cfg(test)]
mod parsers_test;
#[cfg(test)]
mod queue_test;
#[cfg(test)]
mod selection_test;
#[cfg(test)]
mod validation_test;
