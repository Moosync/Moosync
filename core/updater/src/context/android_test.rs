use rstest::rstest;
use tracing_test::traced_test;

use crate::{
    context::android::{OWN_ANDROID_PACKAGE, classify_android_installer},
    models::InstallKind,
};

#[rstest]
#[case(None, InstallKind::AndroidManual)]
#[case(Some(""), InstallKind::AndroidManual)]
#[case(Some(OWN_ANDROID_PACKAGE), InstallKind::AndroidManual)]
#[case(
    Some("com.google.android.packageinstaller"),
    InstallKind::AndroidManual
)]
#[case(Some("com.android.packageinstaller"), InstallKind::AndroidManual)]
#[case(
    Some("com.samsung.android.packageinstaller"),
    InstallKind::AndroidManual
)]
#[case(Some("com.miui.packageinstaller"), InstallKind::AndroidManual)]
#[case(Some("com.oplus.appdetail"), InstallKind::AndroidManual)]
#[case(Some("com.coloros.appdetail"), InstallKind::AndroidManual)]
#[case(Some("com.android.shell"), InstallKind::AndroidManual)]
#[case(Some("com.android.vending"), InstallKind::ManagedByPackageManager { manager: "Google Play".to_string() })]
#[case(Some("org.fdroid.fdroid"), InstallKind::ManagedByPackageManager { manager: "F-Droid".to_string() })]
#[case(Some("com.looker.droidify"), InstallKind::ManagedByPackageManager { manager: "F-Droid".to_string() })]
#[case(Some("com.aurora.store"), InstallKind::ManagedByPackageManager { manager: "Aurora Store".to_string() })]
#[case(Some("dev.imranr.obtainium"), InstallKind::ManagedByPackageManager { manager: "Obtainium".to_string() })]
#[case(Some("com.sec.android.app.samsungapps"), InstallKind::ManagedByPackageManager { manager: "Galaxy Store".to_string() })]
#[case(Some("com.amazon.venezia"), InstallKind::ManagedByPackageManager { manager: "Amazon Appstore".to_string() })]
#[case(Some("app.accrescent.client"), InstallKind::ManagedByPackageManager { manager: "Accrescent".to_string() })]
#[case(Some("com.example.unknownstore"), InstallKind::ManagedByPackageManager { manager: "App Store".to_string() })]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_classify_android_installer(#[case] installer: Option<&str>, #[case] expected: InstallKind) {
    let result = classify_android_installer(installer, OWN_ANDROID_PACKAGE);

    assert_eq!(result, expected);
}
