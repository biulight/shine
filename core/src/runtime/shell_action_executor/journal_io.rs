use super::*;

pub(super) async fn load_shell_operation_journal(
    host: &impl FileSystemObservationHost,
    shine_dir: &Path,
) -> Result<Option<(ShellOperationJournalV1, Vec<u8>)>> {
    let path = shine_dir.join(SHELL_OPERATION_JOURNAL_FILE);
    let Some(bytes) = crate::runtime::inspection::read_journal(host, &path).await? else {
        return Ok(None);
    };
    let journal = parse_shell_journal(&bytes)?;
    Ok(Some((journal, bytes)))
}

pub(super) fn parse_shell_journal(bytes: &[u8]) -> Result<ShellOperationJournalV1> {
    let journal: ShellOperationJournalV1 = toml::from_slice(bytes).map_err(|_| {
        anyhow::anyhow!("failed to parse Shell operation journal (contents omitted)")
    })?;
    journal.validate()?;
    Ok(journal)
}

pub(super) async fn save_shell_operation_journal(
    host: &impl FileSystemHost,
    shine_dir: &Path,
    journal: &ShellOperationJournalV1,
) -> Result<()> {
    journal.validate()?;
    let bytes = toml::to_string_pretty(journal).context("serializing Shell operation journal")?;
    host.write_atomic(
        &shine_dir.join(SHELL_OPERATION_JOURNAL_FILE),
        bytes.as_bytes(),
    )
    .await
    .map_err(|error| error.into_anyhow("writing Shell operation journal"))
}

pub(super) async fn remove_shell_operation_journal(
    host: &impl FileSystemHost,
    shine_dir: &Path,
) -> Result<()> {
    match host
        .remove_file(&shine_dir.join(SHELL_OPERATION_JOURNAL_FILE))
        .await
    {
        Ok(()) => Ok(()),
        Err(error) if error.is_not_found() => Ok(()),
        Err(error) => Err(error.into_anyhow("removing Shell operation journal")),
    }
}
