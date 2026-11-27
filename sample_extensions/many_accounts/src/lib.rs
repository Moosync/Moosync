#![no_main]

use moosync_edk::{
    MoosyncResult,
    api::{
        Accounts, ContextMenu, DatabaseEvents, Extension, PlayerEvents, PlayerProvider,
        PreferenceEvents, Provider, register_extension, set_account,
    },
    types::{
        ExtensionAccountDetail, PerformAccountLoginRequest, PerformAccountLoginResponse,
        SetAccountRequest,
    },
};

struct ManyAccountsExtension;

impl Extension for ManyAccountsExtension {}
impl Provider for ManyAccountsExtension {}
impl PlayerProvider for ManyAccountsExtension {}
impl PlayerEvents for ManyAccountsExtension {}
impl DatabaseEvents for ManyAccountsExtension {}
impl PreferenceEvents for ManyAccountsExtension {}
impl ContextMenu for ManyAccountsExtension {}

impl Accounts for ManyAccountsExtension {
    fn perform_account_login(
        &self,
        req: PerformAccountLoginRequest,
    ) -> MoosyncResult<PerformAccountLoginResponse> {
        let _ = set_account(SetAccountRequest {
            account: Some(ExtensionAccountDetail {
                id: req.account_id.clone(),
                name: format!("Account {}", req.account_id),
                bg_color: "#65cb88".to_string(),
                icon: String::new(),
                logged_in: req.login_status,
                username: req.login_status.then(|| format!("user_{}", req.account_id)),
                ..Default::default()
            }),
        });
        Ok(PerformAccountLoginResponse::default())
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn init() {
    let _ = register_extension(Box::new(ManyAccountsExtension));
    for idx in 1..=30 {
        let logged_in = idx % 2 == 0;
        let _ = set_account(SetAccountRequest {
            account: Some(ExtensionAccountDetail {
                id: format!("account_{idx}"),
                name: format!("Sample Account {idx}"),
                bg_color: if logged_in {
                    "#65cb88".to_string()
                } else {
                    "#565656".to_string()
                },
                icon: String::new(),
                logged_in,
                username: logged_in.then(|| format!("user_{idx}")),
                ..Default::default()
            }),
        });
    }
}
