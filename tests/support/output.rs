use std::process::Output;

#[track_caller]
pub fn assert_stderr_contains(output: &Output, needle: &str) {
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(needle),
        "expected stderr to contain {needle:?}\n{output:?}"
    );
}

#[track_caller]
pub fn assert_failed_with(output: &Output, needle: &str) {
    assert!(
        !output.status.success(),
        "expected failure with {needle:?} on stderr\n{output:?}"
    );
    assert_stderr_contains(output, needle);
}
