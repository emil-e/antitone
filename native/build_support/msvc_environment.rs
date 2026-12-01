/// Variables the Visual Studio developer prompt exports, captured from `VsDevCmd.bat` itself.
pub fn developer_environment() -> Vec<(String, String)> {
    let vswhere = std::path::Path::new(&std::env::var("ProgramFiles(x86)").unwrap_or_default())
        .join("Microsoft Visual Studio/Installer/vswhere.exe");
    if !vswhere.exists() {
        return Vec::new();
    }
    let Ok(output) = std::process::Command::new(&vswhere)
        .args([
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
        ])
        .output()
    else {
        return Vec::new();
    };
    let installation = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if installation.is_empty() {
        return Vec::new();
    }
    let devcmd = std::path::Path::new(&installation).join("Common7/Tools/VsDevCmd.bat");
    if !devcmd.exists() {
        return Vec::new();
    }
    // A batch file avoids the argument quoting that `cmd /c "<command>"` needs here.
    let script = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("devcmd.bat");
    let contents = format!(
        "@call \"{}\" -arch=x64 -host_arch=x64 >nul\r\n@set\r\n",
        devcmd.display()
    );
    if std::fs::write(&script, contents).is_err() {
        return Vec::new();
    }
    let Ok(captured) = std::process::Command::new("cmd")
        .arg("/c")
        .arg(&script)
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&captured.stdout)
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}
