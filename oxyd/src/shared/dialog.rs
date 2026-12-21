//! Plattformübergreifende kleine Desktop-Dialoge.
//!
//! Auf Linux/Unix wird `zenity` genutzt. Auf Windows laufen kleine
//! `System.Windows.Forms`-Dialoge über PowerShell ohne Konsolenfenster.
//! Alle Nutzereingaben werden über Umgebungsvariablen an PowerShell übergeben,
//! sodass keine String-Escaping- oder Injection-Probleme entstehen.

use std::path::PathBuf;

#[cfg(target_os = "windows")]
fn run_powershell(script: &str, envs: &[(&str, &str)]) -> Option<std::process::Output> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = super::command("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().ok()
}

pub fn prompt_text(title: &str, text: &str, default: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$form = New-Object System.Windows.Forms.Form
$form.Text = $env:OXYD_DLG_TITLE
$form.StartPosition = 'CenterScreen'
$form.FormBorderStyle = 'FixedDialog'
$form.MaximizeBox = $false
$form.MinimizeBox = $false
$form.TopMost = $true
$form.ClientSize = New-Object System.Drawing.Size(420, 128)
$label = New-Object System.Windows.Forms.Label
$label.Text = $env:OXYD_DLG_TEXT
$label.AutoSize = $false
$label.SetBounds(12, 12, 396, 22)
$box = New-Object System.Windows.Forms.TextBox
$box.Text = $env:OXYD_DLG_DEFAULT
$box.SetBounds(12, 40, 396, 24)
$ok = New-Object System.Windows.Forms.Button
$ok.Text = 'OK'
$ok.DialogResult = [System.Windows.Forms.DialogResult]::OK
$ok.SetBounds(246, 82, 76, 28)
$cancel = New-Object System.Windows.Forms.Button
$cancel.Text = 'Abbrechen'
$cancel.DialogResult = [System.Windows.Forms.DialogResult]::Cancel
$cancel.SetBounds(332, 82, 76, 28)
$form.AcceptButton = $ok
$form.CancelButton = $cancel
$form.Controls.AddRange(@($label, $box, $ok, $cancel))
if ($form.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    [Console]::Out.Write($box.Text)
    exit 0
}
exit 1
"#;
        let out = run_powershell(
            script,
            &[
                ("OXYD_DLG_TITLE", title),
                ("OXYD_DLG_TEXT", text),
                ("OXYD_DLG_DEFAULT", default),
            ],
        )?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = super::command("zenity")
            .args([
                "--entry",
                &format!("--title={title}"),
                &format!("--text={text}"),
                &format!("--entry-text={default}"),
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
}

pub fn confirm(title: &str, text: &str, ok_label: &str, cancel_label: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        let _ = (ok_label, cancel_label);
        let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$res = [System.Windows.Forms.MessageBox]::Show(
    $env:OXYD_DLG_TEXT,
    $env:OXYD_DLG_TITLE,
    [System.Windows.Forms.MessageBoxButtons]::OKCancel,
    [System.Windows.Forms.MessageBoxIcon]::Question
)
if ($res -eq [System.Windows.Forms.DialogResult]::OK) { exit 0 }
exit 1
"#;
        run_powershell(
            script,
            &[("OXYD_DLG_TITLE", title), ("OXYD_DLG_TEXT", text)],
        )
        .is_some_and(|o| o.status.success())
    }
    #[cfg(not(target_os = "windows"))]
    {
        super::command("zenity")
            .env_remove("LD_LIBRARY_PATH")
            .args([
                "--question",
                "--default-cancel",
                &format!("--title={title}"),
                &format!("--text={text}"),
                &format!("--ok-label={ok_label}"),
                &format!("--cancel-label={cancel_label}"),
            ])
            .status()
            .is_ok_and(|s| s.success())
    }
}

pub fn alert_error(title: &str, text: &str) {
    #[cfg(target_os = "windows")]
    {
        let script = r#"
Add-Type -AssemblyName System.Windows.Forms
[void][System.Windows.Forms.MessageBox]::Show(
    $env:OXYD_DLG_TEXT,
    $env:OXYD_DLG_TITLE,
    [System.Windows.Forms.MessageBoxButtons]::OK,
    [System.Windows.Forms.MessageBoxIcon]::Error
)
"#;
        let _ = run_powershell(
            script,
            &[("OXYD_DLG_TITLE", title), ("OXYD_DLG_TEXT", text)],
        );
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = super::command("zenity")
            .env_remove("LD_LIBRARY_PATH")
            .args([
                "--error",
                &format!("--title={title}"),
                &format!("--text={text}"),
            ])
            .status();
    }
}

pub fn pick_save_text_file(title: &str, default_name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms
$dlg = New-Object System.Windows.Forms.SaveFileDialog
$dlg.Title = $env:OXYD_DLG_TITLE
$dlg.FileName = $env:OXYD_DLG_DEFAULT
$dlg.Filter = 'Text und Markdown (*.txt;*.md;*.markdown)|*.txt;*.md;*.markdown|Alle Dateien (*.*)|*.*'
$dlg.OverwritePrompt = $true
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    [Console]::Out.Write($dlg.FileName)
    exit 0
}
exit 1
"#;
        let out = run_powershell(
            script,
            &[("OXYD_DLG_TITLE", title), ("OXYD_DLG_DEFAULT", default_name)],
        )?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = super::command("zenity")
            .args([
                "--file-selection",
                "--save",
                "--confirm-overwrite",
                &format!("--title={title}"),
                &format!("--filename={default_name}"),
                "--file-filter=Text und Markdown (*.txt *.md *.markdown)|*.txt *.md *.markdown",
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
}

pub fn pick_open_html_file(title: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms
$dlg = New-Object System.Windows.Forms.OpenFileDialog
$dlg.Title = $env:OXYD_DLG_TITLE
$dlg.Filter = 'HTML-Lesezeichen (*.html;*.htm)|*.html;*.htm|Alle Dateien (*.*)|*.*'
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    [Console]::Out.Write($dlg.FileName)
    exit 0
}
exit 1
"#;
        let out = run_powershell(script, &[("OXYD_DLG_TITLE", title)])?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = super::command("zenity")
            .args([
                "--file-selection",
                &format!("--title={title}"),
                "--file-filter=HTML-Lesezeichen (*.html *.htm)|*.html *.htm",
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
}

pub fn pick_open_theme_file(title: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms
$dlg = New-Object System.Windows.Forms.OpenFileDialog
$dlg.Title = $env:OXYD_DLG_TITLE
$dlg.Filter = 'BetterDiscord-Themes (*.theme.css;*.css)|*.theme.css;*.css|Alle Dateien (*.*)|*.*'
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    [Console]::Out.Write($dlg.FileName)
    exit 0
}
exit 1
"#;
        let out = run_powershell(script, &[("OXYD_DLG_TITLE", title)])?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = super::command("zenity")
            .env_remove("LD_LIBRARY_PATH")
            .args([
                "--file-selection",
                &format!("--title={title}"),
                "--file-filter=BetterDiscord-Themes (*.theme.css *.css)|*.theme.css *.css",
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
}

pub fn pick_save_html_file(title: &str, default_name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms
$dlg = New-Object System.Windows.Forms.SaveFileDialog
$dlg.Title = $env:OXYD_DLG_TITLE
$dlg.FileName = $env:OXYD_DLG_DEFAULT
$dlg.Filter = 'HTML-Lesezeichen (*.html;*.htm)|*.html;*.htm|Alle Dateien (*.*)|*.*'
$dlg.OverwritePrompt = $true
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    [Console]::Out.Write($dlg.FileName)
    exit 0
}
exit 1
"#;
        let out = run_powershell(
            script,
            &[("OXYD_DLG_TITLE", title), ("OXYD_DLG_DEFAULT", default_name)],
        )?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = super::command("zenity")
            .args([
                "--file-selection",
                "--save",
                "--confirm-overwrite",
                &format!("--title={title}"),
                &format!("--filename={default_name}"),
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
}
