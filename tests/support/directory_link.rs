pub fn link_directory(target: &std::path::Path, link: &std::path::Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        // mklink interprets a slash inside an unquoted path as a switch.
        let result = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link.iter().collect::<std::path::PathBuf>())
            .arg(target.iter().collect::<std::path::PathBuf>())
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(link.canonicalize().unwrap(), target.canonicalize().unwrap());
    }
}
