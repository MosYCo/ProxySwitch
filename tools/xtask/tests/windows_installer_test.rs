use backswitch_tools::package_release::nsis_script;
use backswitch_tools::util;
use std::fs;

#[test]
fn windows_nsis_installer_stops_installed_caddy_and_running_app_before_replacing_files() {
    let root = util::project_root();
    let template = fs::read_to_string(root.join("packaging/windows/installer.nsi")).unwrap();
    assert!(template.contains("stop-installed-caddy.ps1"));
    assert!(template.contains("taskkill /IM backswitch.exe /F"));
    assert!(template.contains("RMDir /r \"$INSTDIR\""));
    let script = nsis_script(
        &template,
        "C:\\out\\BackSwitch.exe",
        "C:\\stage",
        "C:\\repo",
        "0.3.0",
    );
    assert!(!script.contains("{{"));
    assert!(script.contains("OutFile \"C:\\out\\BackSwitch.exe\""));
    assert!(script.contains("BrandingText \"BackSwitch 0.3.0\""));
    let stopper =
        fs::read_to_string(root.join("packaging/windows/stop-installed-caddy.ps1")).unwrap();
    assert!(stopper.contains("InstallDirectory 'caddy.exe'"));
    assert!(stopper.contains("OrdinalIgnoreCase"));
}
