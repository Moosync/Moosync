extern crate proc_macro;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};

#[cfg(test)]
mod lib_test;

#[proc_macro]
pub fn generate_theme_impl(input: TokenStream) -> TokenStream {
    let path_str = syn::parse_macro_input!(input as syn::LitStr).value();
    let content = match read_file(&path_str) {
        Ok(c) => c,
        Err(e) => panic!(
            "Failed to read slint constants file '{}': {:?}",
            path_str, e
        ),
    };
    generate_theme_impl_from_content(&content).into()
}

pub(crate) fn generate_theme_impl_from_content(content: &str) -> TokenStream2 {
    let properties = parse_slint_theme(content);

    let mut get_arms = Vec::new();
    let mut set_arms = Vec::new();

    for (name, _prop_type, _default_val) in &properties {
        let name_str = name.as_str();

        // Setup proto fields or constants map
        match name_str {
            "primary" => {
                get_arms.push(quote! {
                    "primary" => if !self.primary.is_empty() { Some(self.primary.clone()) } else { self.constants.get(key).cloned() },
                });
                set_arms.push(quote! {
                    "primary" => {
                        self.primary = value;
                        self.constants.remove("primary");
                    }
                });
            }
            "secondary" => {
                get_arms.push(quote! {
                    "secondary" => if !self.secondary.is_empty() { Some(self.secondary.clone()) } else { self.constants.get(key).cloned() },
                });
                set_arms.push(quote! {
                    "secondary" => {
                        self.secondary = value;
                        self.constants.remove("secondary");
                    }
                });
            }
            "tertiary" => {
                get_arms.push(quote! {
                    "tertiary" => if !self.tertiary.is_empty() { Some(self.tertiary.clone()) } else { self.constants.get(key).cloned() },
                });
                set_arms.push(quote! {
                    "tertiary" => {
                        self.tertiary = value;
                        self.constants.remove("tertiary");
                    }
                });
            }
            "textPrimary" => {
                get_arms.push(quote! {
                    "textPrimary" => if !self.text_primary.is_empty() { Some(self.text_primary.clone()) } else { self.constants.get(key).cloned() },
                });
                set_arms.push(quote! {
                    "textPrimary" => {
                        self.text_primary = value;
                        self.constants.remove("textPrimary");
                        self.constants.remove("text_primary");
                    }
                });
            }
            "textSecondary" => {
                get_arms.push(quote! {
                    "textSecondary" => if !self.text_secondary.is_empty() { Some(self.text_secondary.clone()) } else { self.constants.get(key).cloned() },
                });
                set_arms.push(quote! {
                    "textSecondary" => {
                        self.text_secondary = value;
                        self.constants.remove("textSecondary");
                        self.constants.remove("text_secondary");
                    }
                });
            }
            "textInverse" => {
                get_arms.push(quote! {
                    "textInverse" => if !self.text_inverse.is_empty() { Some(self.text_inverse.clone()) } else { self.constants.get(key).cloned() },
                });
                set_arms.push(quote! {
                    "textInverse" => {
                        self.text_inverse = value;
                        self.constants.remove("textInverse");
                        self.constants.remove("text_inverse");
                    }
                });
            }
            "accent" => {
                get_arms.push(quote! {
                    "accent" => if !self.accent.is_empty() { Some(self.accent.clone()) } else { self.constants.get(key).cloned() },
                });
                set_arms.push(quote! {
                    "accent" => {
                        self.accent = value;
                        self.constants.remove("accent");
                    }
                });
            }
            "divider" => {
                get_arms.push(quote! {
                    "divider" => if !self.divider.is_empty() { Some(self.divider.clone()) } else { self.constants.get(key).cloned() },
                });
                set_arms.push(quote! {
                    "divider" => {
                        self.divider = value;
                        self.constants.remove("divider");
                    }
                });
            }
            _ => {}
        }
    }

    let mut key_inserts = Vec::new();
    let mut default_setters = Vec::new();
    for (name, _prop_type, default_val) in &properties {
        let name_str = name.as_str();
        key_inserts.push(quote! {
            keys.insert(#name_str.to_string());
        });
        default_setters.push(quote! {
            item.set_constant(#name_str, #default_val.into());
        });
    }

    let get_all_keys_body = quote! {
        let mut keys = std::collections::HashSet::new();
        #(#key_inserts)*
        for k in self.constants.keys() {
            keys.insert(k.clone());
        }
        keys
    };
    let default_theme_item_body = quote! {
        let mut item = ThemeItem::default();
        #(#default_setters)*
        item
    };

    let expanded = quote! {
        pub trait ThemeItemExt {
            fn get_constant(&self, key: &str) -> Option<String>;
            fn set_constant(&mut self, key: &str, value: String);
            fn get_all_keys(&self) -> std::collections::HashSet<String>;
        }

        impl ThemeItemExt for ThemeItem {
            #[tracing::instrument(level = "debug", skip_all)]
            fn get_constant(&self, key: &str) -> Option<String> {
                match key {
                    #(#get_arms)*
                    _ => self.constants.get(key).cloned(),
                }
            }

            #[tracing::instrument(level = "debug", skip_all)]
            fn set_constant(&mut self, key: &str, value: String) {
                match key {
                    #(#set_arms)*
                    _ => {
                        self.constants.insert(key.to_string(), value);
                    }
                }
            }

            #[tracing::instrument(level = "debug", skip_all)]
            fn get_all_keys(&self) -> std::collections::HashSet<String> {
                #get_all_keys_body
            }
        }

        #[tracing::instrument(level = "debug", skip_all)]
        pub fn get_default_theme_item() -> ThemeItem {
            #default_theme_item_body
        }
    };

    expanded
}

struct ThemeApplyInput {
    path: syn::LitStr,
    theme_global: syn::Expr,
    name: syn::Expr,
    set_color: syn::Expr,
    set_length: syn::Expr,
}

impl syn::parse::Parse for ThemeApplyInput {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let path: syn::LitStr = input.parse()?;
        input.parse::<syn::Token![,]>()?;
        let theme_global: syn::Expr = input.parse()?;
        input.parse::<syn::Token![,]>()?;
        let name: syn::Expr = input.parse()?;
        input.parse::<syn::Token![,]>()?;
        let set_color: syn::Expr = input.parse()?;
        input.parse::<syn::Token![,]>()?;
        let set_length: syn::Expr = input.parse()?;
        Ok(ThemeApplyInput {
            path,
            theme_global,
            name,
            set_color,
            set_length,
        })
    }
}

#[proc_macro]
pub fn generate_theme_apply(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as ThemeApplyInput);
    let path_str = input.path.value();
    let content = match read_file(&path_str) {
        Ok(c) => c,
        Err(e) => panic!(
            "Failed to read slint constants file '{}': {:?}",
            path_str, e
        ),
    };
    generate_theme_apply_from_content(
        &content,
        &input.theme_global,
        &input.name,
        &input.set_color,
        &input.set_length,
    )
    .into()
}

pub(crate) fn generate_theme_apply_from_content(
    content: &str,
    theme_global: &syn::Expr,
    name: &syn::Expr,
    set_color: &syn::Expr,
    set_length: &syn::Expr,
) -> TokenStream2 {
    let properties = parse_slint_theme(content);

    let mut arms = Vec::new();
    for (name, prop_type, _) in properties {
        let name_str = name.as_str();
        let setter = format_ident!("set_{}", name);
        if prop_type == "color" {
            arms.push(quote! {
                #name_str => #set_color(&|c| #theme_global.#setter(c)),
            });
        } else if prop_type == "length" {
            arms.push(quote! {
                #name_str => #set_length(&|l| #theme_global.#setter(l)),
            });
        }
    }

    quote! {
        match #name {
            #(#arms)*
            _ => {}
        }
    }
}

#[proc_macro]
pub fn generate_theme_ui_helpers(input: TokenStream) -> TokenStream {
    let path_str = syn::parse_macro_input!(input as syn::LitStr).value();
    let content = match read_file(&path_str) {
        Ok(c) => c,
        Err(e) => panic!(
            "Failed to read slint constants file '{}': {:?}",
            path_str, e
        ),
    };
    generate_theme_ui_helpers_from_content(&content).into()
}

pub(crate) fn generate_theme_ui_helpers_from_content(content: &str) -> TokenStream2 {
    let constant_pushers = build_constant_pushers(&parse_slint_theme(content));

    quote! {
        #[tracing::instrument(level = "debug", skip_all)]
        pub fn update_theme_constants_ui(
            main_window: &crate::MainWindow,
            theme: &themes_proto::moosync::types::ThemeDetails,
            default_item: &themes_proto::moosync::types::ThemeItem,
        ) {
            let explicit_item = theme.theme.as_ref();
            let mut constants_vec = Vec::new();

            #(#constant_pushers)*

            let model = slint::VecModel::default();
            for c in constants_vec {
                model.push(c);
            }
            main_window.global::<crate::ThemesPageProps>().set_theme_constants(slint::ModelRc::new(model));
        }
    }
}

fn build_constant_pushers(properties: &[(String, String, String)]) -> Vec<TokenStream2> {
    let mut constant_pushers = Vec::new();
    for (name, prop_type, _) in properties {
        let name_str = name.as_str();
        if prop_type == "color" {
            constant_pushers.push(quote! {
                {
                    let val = explicit_item
                        .and_then(|item| item.get_constant(#name_str))
                        .or_else(|| default_item.get_constant(#name_str))
                        .unwrap_or_default();
                    let color = parse_color(&val).unwrap_or_default();
                    constants_vec.push(crate::ThemeConstant {
                        name: #name_str.into(),
                        value: val.into(),
                        is_color: true,
                        color_value: crate::RgbaColor {
                            r: color.red() as f32,
                            g: color.green() as f32,
                            b: color.blue() as f32,
                            a: color.alpha() as f32 / 255.0,
                        },
                    });
                }
            });
        } else if prop_type == "length" {
            constant_pushers.push(quote! {
                {
                    let val = explicit_item
                        .and_then(|item| item.get_constant(#name_str))
                        .or_else(|| default_item.get_constant(#name_str))
                        .unwrap_or_default();
                    let val_num = if val.ends_with("px") { &val[..val.len() - 2] } else { &val };
                    constants_vec.push(crate::ThemeConstant {
                        name: #name_str.into(),
                        value: val_num.into(),
                        is_color: false,
                        color_value: crate::RgbaColor {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
                        },
                    });
                }
            });
        }
    }
    constant_pushers
}

fn find_file_in_ancestors(mut dir: std::path::PathBuf, path_str: &str) -> Option<String> {
    loop {
        let is_root = dir.join("WORKSPACE").exists()
            || dir.join("WORKSPACE.bazel").exists()
            || dir.join("Cargo.toml").exists();
        if is_root {
            let path = dir.join(path_str);
            if path.exists() {
                return std::fs::read_to_string(path).ok();
            }
        }
        let parent = dir.parent()?;
        dir = parent.to_path_buf();
    }
}

fn read_file(path_str: &str) -> std::io::Result<String> {
    use std::path::PathBuf;

    // 1. Try manifest dir
    if let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let path = PathBuf::from(manifest_dir).join(path_str);
        if path.exists() {
            return std::fs::read_to_string(path);
        }
    }

    // 2. Try current dir
    if let Ok(current_dir) = std::env::current_dir() {
        let path = current_dir.join(path_str);
        if path.exists() {
            return std::fs::read_to_string(path);
        }

        // 3. Try walking up to find WORKSPACE or Cargo.toml
        if let Some(content) = find_file_in_ancestors(current_dir, path_str) {
            return Ok(content);
        }
    }

    // 4. Just try path directly
    std::fs::read_to_string(path_str)
}

fn find_theme_block(content: &str) -> Option<&str> {
    let theme_start = content.find("global Theme")?;
    let brace_start = content[theme_start..].find('{')?;
    let start_idx = theme_start + brace_start + 1;
    let mut brace_count = 1;
    for (i, c) in content[start_idx..].char_indices() {
        match c {
            '{' => brace_count += 1,
            '}' => {
                brace_count -= 1;
                if brace_count == 0 {
                    return Some(&content[start_idx..start_idx + i]);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_theme_property(statement: &str) -> Option<(String, String, String)> {
    let prop_idx = statement.find("property")?;
    let after_prop = statement[prop_idx + 8..].trim();
    if !after_prop.starts_with('<') {
        return None;
    }
    let type_end = after_prop.find('>')?;
    let prop_type = after_prop[1..type_end].trim().to_string();
    let after_type = after_prop[type_end + 1..].trim();
    if let Some(colon_idx) = after_type.find(':') {
        let prop_name = after_type[..colon_idx].trim().to_string();
        let default_val = after_type[colon_idx + 1..].trim().to_string();
        Some((prop_name, prop_type, default_val))
    } else {
        let prop_name = after_type.trim().to_string();
        Some((prop_name, prop_type, String::new()))
    }
}

fn parse_slint_theme(content: &str) -> Vec<(String, String, String)> {
    let mut properties = Vec::new();
    let content = strip_comments(content);

    let Some(theme_block) = find_theme_block(&content) else {
        return properties;
    };

    for statement in theme_block.split(';') {
        let statement = statement.trim();
        if statement.is_empty() {
            continue;
        }
        if let Some(prop) = parse_theme_property(statement) {
            properties.push(prop);
        }
    }
    properties
}

fn skip_line_comment<I: Iterator<Item = char>>(chars: &mut I) {
    for next_c in chars.by_ref() {
        if next_c == '\n' {
            break;
        }
    }
}

fn skip_block_comment<I: Iterator<Item = char>>(chars: &mut std::iter::Peekable<I>) {
    while let Some(next_c) = chars.next() {
        if next_c == '*' && chars.peek() == Some(&'/') {
            chars.next();
            break;
        }
    }
}

fn strip_comments(content: &str) -> String {
    let mut result = String::new();
    let mut chars = content.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '/' && chars.peek() == Some(&'/') {
            chars.next();
            skip_line_comment(&mut chars);
            result.push('\n');
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            skip_block_comment(&mut chars);
        } else {
            result.push(c);
        }
    }
    result
}
