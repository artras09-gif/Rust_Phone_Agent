use super::{Job, Status};
use rusqlite::{params, Connection, OpenFlags, Transaction, TransactionBehavior};
use std::{fs, io, path::Path};

const SCHEMA_VERSION: i64 = 1;

fn initialize(db: &Transaction<'_>, path: &Path) -> io::Result<()> {
    let version: i64 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(io::Error::other)?;
    match version {
        SCHEMA_VERSION => return Ok(()),
        0 => {}
        _ => {
            return Err(io::Error::other(format!(
                "Неизвестная версия очереди SQLite: {version}"
            )))
        }
    }

    let legacy: Vec<Job> = match fs::read(path.with_file_name("jobs.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    db.execute_batch(
        "CREATE TABLE jobs (
            position INTEGER PRIMARY KEY,
            body TEXT NOT NULL
        );",
    )
    .map_err(io::Error::other)?;
    write_jobs(db, &legacy)?;
    db.pragma_update(None, "user_version", SCHEMA_VERSION)
        .map_err(io::Error::other)
}

fn write_jobs(db: &Transaction<'_>, jobs: &[Job]) -> io::Result<()> {
    let mut upsert = db
        .prepare(
            "INSERT INTO jobs (position, body) VALUES (?1, ?2)
             ON CONFLICT(position) DO UPDATE SET body = excluded.body
             WHERE jobs.body <> excluded.body",
        )
        .map_err(io::Error::other)?;
    for (position, job) in jobs.iter().enumerate() {
        let body = serde_json::to_string(job)?;
        upsert
            .execute(params![position, body])
            .map_err(io::Error::other)?;
    }
    db.execute("DELETE FROM jobs WHERE position >= ?1", [jobs.len()])
        .map_err(io::Error::other)?;
    Ok(())
}

fn in_queue<T>(
    path: &Path,
    operation: impl FnOnce(&Transaction<'_>) -> io::Result<T>,
) -> io::Result<T> {
    let mut db = Connection::open(path).map_err(io::Error::other)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(io::Error::other)?;
    initialize(&tx, path)?;
    let value = operation(&tx)?;
    tx.commit().map_err(io::Error::other)?;
    Ok(value)
}

fn read_jobs(db: &Connection) -> io::Result<Vec<Job>> {
    let mut query = db
        .prepare("SELECT body FROM jobs ORDER BY position")
        .map_err(io::Error::other)?;
    let rows = query
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(io::Error::other)?;
    rows.map(|row| Ok(serde_json::from_str(&row.map_err(io::Error::other)?)?))
        .collect()
}

pub(super) fn snapshot(path: &Path) -> io::Result<Vec<Job>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(io::Error::other)?;
    read_jobs(&db)
}

pub(super) fn restore(path: &Path) -> io::Result<Vec<Job>> {
    in_queue(path, |tx| {
        let mut jobs = read_jobs(tx)?;
        let mut interrupted = jobs
            .iter_mut()
            .filter(|job| job.status == Status::Running)
            .peekable();
        if interrupted.peek().is_some() {
            for job in interrupted {
                job.status = Status::Uncertain;
            }
            write_jobs(tx, &jobs)?;
        }
        Ok(jobs)
    })
}

pub(super) fn save(path: &Path, jobs: &[Job]) -> io::Result<()> {
    in_queue(path, |tx| write_jobs(tx, jobs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_once_and_persists_interrupted_jobs_for_review() {
        let profile = tempfile::tempdir().unwrap();
        let db_path = profile.path().join("jobs.sqlite");
        let legacy = profile.path().join("jobs.json");
        let original = br#"[
            {"phone":"redmi-1","model":"Redmi","path":"one.mp4","at":100,"status":"Running"},
            {"phone":"redmi-2","model":"Redmi","path":"two.mp4","at":200,"status":"Waiting"}
        ]"#;
        fs::write(&legacy, original).unwrap();

        let mut jobs = restore(&db_path).unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(jobs[0].status == Status::Uncertain);
        assert_eq!(jobs[0].phone, "redmi-1");
        assert!(jobs[1].status == Status::Waiting);
        assert_eq!(fs::read(&legacy).unwrap(), original);
        let db = Connection::open(&db_path).unwrap();
        let body: String = db
            .query_row("SELECT body FROM jobs WHERE position = 0", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(serde_json::from_str::<Job>(&body).unwrap().status == Status::Uncertain);

        jobs.remove(0);
        save(&db_path, &jobs).unwrap();
        let restored = snapshot(&db_path).unwrap();
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].phone, "redmi-2");

        save(&db_path, &[]).unwrap();
        assert!(snapshot(&db_path).unwrap().is_empty());
    }

    #[test]
    fn failed_migration_is_retryable_and_preserves_legacy_data() {
        let profile = tempfile::tempdir().unwrap();
        let db_path = profile.path().join("jobs.sqlite");
        let legacy = profile.path().join("jobs.json");
        fs::write(&legacy, b"[truncated").unwrap();

        assert!(restore(&db_path).is_err());
        assert!(save(&db_path, &[]).is_err());
        assert_eq!(fs::read(&legacy).unwrap(), b"[truncated");

        fs::write(&legacy, b"[]").unwrap();
        assert!(restore(&db_path).unwrap().is_empty());
    }

    #[test]
    fn snapshot_preserves_a_running_job_and_only_startup_recovers_it() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join("jobs.sqlite");
        assert!(snapshot(&path).unwrap().is_empty());
        assert!(!path.exists());
        let job: Job = serde_json::from_value(serde_json::json!({
            "phone":"redmi","model":"Redmi","path":"clip.mp4","at":100,"status":"Running"
        }))
        .unwrap();
        save(&path, &[job]).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(snapshot(&path).unwrap()[0].status == Status::Running);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(restore(&path).unwrap()[0].status == Status::Uncertain);
        assert!(snapshot(&path).unwrap()[0].status == Status::Uncertain);
    }
}
