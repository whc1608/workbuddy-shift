//! Windows 登录自启使用既有的 HKCU Run 通道与任务管理器审批项。

use std::io;
use std::path::Path;
use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE, REG_BINARY};
use winreg::{RegKey, RegValue};

pub(crate) const STARTUP_NAME: &str = "WorkBuddy Shift";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVAL_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub(crate) fn set_enabled(enabled: bool, arg: &str) -> io::Result<()> {
    let root = RegKey::predef(HKEY_CURRENT_USER);
    if enabled {
        enable_at(&root, &std::env::current_exe()?, arg)
    } else {
        disable_at(&root)
    }
}

fn enable_at(root: &RegKey, executable: &Path, arg: &str) -> io::Result<()> {
    let (run, _) = root.create_subkey(RUN_KEY)?;
    // 安装路径可能含空格，Windows 登录命令必须引住完整 exe 路径。
    run.set_value(STARTUP_NAME, &format!("\"{}\" {arg}", executable.display()))?;
    match root.open_subkey_with_flags(APPROVAL_KEY, KEY_SET_VALUE) {
        Ok(approval) => approval.set_raw_value(
            STARTUP_NAME,
            &RegValue {
                vtype: REG_BINARY,
                bytes: vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            },
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn disable_at(root: &RegKey) -> io::Result<()> {
    let run = delete_value_at(root, RUN_KEY);
    let approval = delete_value_at(root, APPROVAL_KEY);
    run.and(approval)
}

fn delete_value_at(root: &RegKey, path: &str) -> io::Result<()> {
    match root
        .open_subkey_with_flags(path, KEY_SET_VALUE)
        .and_then(|key| key.delete_value(STARTUP_NAME))
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_registration_is_idempotent_and_clears_both_values() {
        struct TestKey(String);
        impl Drop for TestKey {
            fn drop(&mut self) {
                let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&self.0);
            }
        }

        let base = RegKey::predef(HKEY_CURRENT_USER);
        let fixture = TestKey(format!(
            r"Software\WorkBuddyShiftQa-{}",
            uuid::Uuid::new_v4()
        ));
        let (root, _) = base.create_subkey(&fixture.0).expect("创建注册表沙箱");
        let (approval, _) = root.create_subkey(APPROVAL_KEY).expect("创建沙箱审批项");
        let exe = Path::new(r"C:\Example Folder\workbuddy-shift-desktop.exe");
        for _ in 0..3 {
            enable_at(&root, exe, "--hidden").expect("开启沙箱自启");
        }

        let run = root.open_subkey(RUN_KEY).expect("打开沙箱登录项");
        assert_eq!(run.enum_values().count(), 1);
        assert_eq!(approval.enum_values().count(), 1);
        let command: String = run.get_value(STARTUP_NAME).expect("读取沙箱登录命令");
        assert_eq!(command, format!("\"{}\" --hidden", exe.display()));
        disable_at(&root).expect("关闭沙箱自启");
        disable_at(&root).expect("关闭已关闭的沙箱自启");
        assert_eq!(run.enum_values().count(), 0);
        assert_eq!(approval.enum_values().count(), 0);
        println!("Run: 1 -> 0, StartupApproved: 1 -> 0, --hidden=true");
    }
}
