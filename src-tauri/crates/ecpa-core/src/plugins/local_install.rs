use super::*;
use std::{fs, io::{Read, Write}, path::{Path, PathBuf}};

fn platform() -> Result<(&'static str, &'static str, &'static str), String> {
    let (os, ext) = match std::env::consts::OS {
        "windows" => ("windows", "dll"), "linux" => ("linux", "so"), "macos" => ("darwin", "dylib"),
        _ => return Err("Unsupported plugin platform".into()),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64", "aarch64" => "arm64", "x86" => "386",
        _ => return Err("Unsupported plugin architecture".into()),
    };
    Ok((os, arch, ext))
}

fn plugin_filename(source: &Path, extension: &str) -> Result<String, String> {
    let name = source.file_name().and_then(|s| s.to_str()).ok_or("Invalid plugin filename")?;
    if !source.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(extension)) {
        return Err(format!("Select a .{extension} plugin binary for this platform (extract archives first)"));
    }
    let stem = source.file_stem().and_then(|s| s.to_str()).ok_or("Invalid plugin filename")?;
    let id = stem.rsplit_once("-v")
        .filter(|(_, v)| v.as_bytes().first().is_some_and(u8::is_ascii_digit) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b)))
        .map_or(stem, |(id, _)| id);
    if id.is_empty() || id.len() > 128 || !id.as_bytes()[0].is_ascii_alphanumeric()
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("Invalid plugin ID in filename".into());
    }
    Ok(name.into())
}

// Exclusive same-volume rename (hard links fail on FAT/exFAT; exists()+rename() races on Unix).
fn publish_plugin(source: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let encode = |p: &Path| p.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<u16>>();
        let (src, dst) = (encode(source), encode(target));
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(src.as_ptr(), dst.as_ptr(), 0) };
        return if ok != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let (src, dst) = (std::ffi::CString::new(source.as_os_str().as_bytes())?, std::ffi::CString::new(target.as_os_str().as_bytes())?);
        #[cfg(target_os = "linux")]
        let res = unsafe { libc::renameat2(libc::AT_FDCWD, src.as_ptr(), libc::AT_FDCWD, dst.as_ptr(), libc::RENAME_NOREPLACE) };
        #[cfg(target_os = "macos")]
        let res = unsafe { libc::renamex_np(src.as_ptr(), dst.as_ptr(), libc::RENAME_EXCL) };
        return if res == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    { let _ = (source, target); Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "Unsupported plugin platform")) }
}

pub(crate) fn copy_plugin(source: &Path, directory: &Path, extension: &str) -> Result<String, String> {
    const LIMIT: u64 = 256 * 1024 * 1024;
    let name = plugin_filename(source, extension)?;
    let mut input = fs::File::open(source).map_err(|e| format!("Cannot open plugin: {e}"))?;
    let meta = input.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > LIMIT {
        return Err("Plugin must be a nonempty regular file no larger than 256 MiB".into());
    }
    fs::create_dir_all(directory).map_err(|e| format!("Cannot create plugin directory: {e}"))?;
    let target = directory.join(name);
    if target.exists() {
        return Err("A plugin file with this name already exists; uninstall it first or select a versioned filename".into());
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let temp = directory.join(format!(".local-install-{}-{nanos}.tmp", std::process::id()));
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|e| e.to_string())?;
    let result = (|| {
        let copied = std::io::copy(&mut (&mut input).take(LIMIT + 1), &mut output).map_err(|e| e.to_string())?;
        if copied != meta.len() || copied > LIMIT { return Err("Plugin file changed during installation".into()); }
        output.flush().and_then(|_| output.sync_all()).map_err(|e| e.to_string())?;
        drop(output);
        publish_plugin(&temp, &target).map_err(|e| format!("Cannot install plugin without overwriting existing files: {e}"))?;
        Ok(target.to_string_lossy().into_owned())
    })();
    let _ = fs::remove_file(&temp);
    result
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn install_local_plugin(
    source: String, gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<String, String> {
    let value = read_management_value(super::request_plugins(&gui_config_state.snapshot()?).await?).await?;
    let dir = value["plugins_dir"].as_str().filter(|s| !s.trim().is_empty()).ok_or("Kernel did not return a plugin directory")?;
    let directory = PathBuf::from(dir);
    let directory = if directory.is_absolute() { directory } else { super::super::core_install_dir()?.join(directory) };
    let (os, arch, ext) = platform()?;
    crate::runtime::async_runtime::spawn_blocking(move || copy_plugin(Path::new(&source), &directory.join(os).join(arch), ext))
        .await.map_err(|e| format!("Local plugin installation failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(prefix: &str) -> PathBuf {
        let root = crate::unique_test_temp_path(prefix);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn exclusive_publication_moves_complete_file_and_rejects_existing_target() {
        let root = temp_root("plugin-publication");
        let (src, dst) = (root.join("staged.tmp"), root.join("plugin.dll"));
        fs::write(&src, b"complete plugin").unwrap();
        publish_plugin(&src, &dst).unwrap();
        assert!(!src.exists() && fs::read(&dst).unwrap() == b"complete plugin");
        fs::write(&src, b"replacement").unwrap();
        assert!(publish_plugin(&src, &dst).is_err());
        assert_eq!((fs::read(&dst).unwrap(), fs::read(&src).unwrap()), (b"complete plugin".to_vec(), b"replacement".to_vec()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filenames_match_kernel_discovery() {
        assert!(plugin_filename(Path::new("router-v1.2.3.dll"), "dll").is_ok());
        for bad in ["router.zip", "bad name.dll", ".dll"] { assert!(plugin_filename(Path::new(bad), "dll").is_err(), "{bad}"); }
    }

    #[test]
    fn copy_is_complete_and_never_overwrites() {
        let root = temp_root("local-plugin");
        let (src, dir) = (root.join("sample.dll"), root.join("plugins/windows/amd64"));
        fs::write(&src, b"plugin fixture").unwrap();
        assert_eq!(fs::read(copy_plugin(&src, &dir, "dll").unwrap()).unwrap(), b"plugin fixture");
        fs::write(&src, b"replacement").unwrap();
        assert!(copy_plugin(&src, &dir, "dll").is_err());
        assert_eq!((fs::read(dir.join("sample.dll")).unwrap(), fs::read_dir(dir).unwrap().count()), (b"plugin fixture".to_vec(), 1));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_inputs_do_not_create_installation_files() {
        let root = temp_root("invalid-local-plugin");
        let (src, dir) = (root.join("empty.dll"), root.join("plugins"));
        fs::write(&src, []).unwrap();
        assert!(copy_plugin(&src, &dir, "dll").is_err());
        fs::File::create(&src).unwrap().set_len(256 * 1024 * 1024 + 1).unwrap();
        assert!(copy_plugin(&src, &dir, "dll").is_err() && !dir.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
