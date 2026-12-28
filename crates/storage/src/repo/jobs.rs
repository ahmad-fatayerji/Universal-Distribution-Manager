//! History of finished jobs.

use rusqlite::params;
use udm_core::{CollectionId, JobId, Result};

use super::{execute, id, rows};
use crate::Database;

pub const JOB_HISTORY_LIMIT: u32 = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    pub id: JobId,
    /// The engine's name for the kind of job.
    pub kind: String,
    pub subject: String,
    pub collection: Option<CollectionId>,
    /// The engine's encoding of how it ended.
    pub outcome: String,
    pub started: i64,
    pub finished: i64,
}

impl Database {
    /// Records a finished job and drops the oldest beyond
    /// [`JOB_HISTORY_LIMIT`].
    pub fn record_job(&self, job: &JobRecord) -> Result<()> {
        self.write(|tx| {
            execute(
                tx,
                "INSERT OR REPLACE INTO jobs VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    job.id.0.as_bytes(),
                    job.kind,
                    job.subject,
                    job.collection.map(|c| c.0.into_bytes()),
                    job.outcome,
                    job.started,
                    job.finished
                ],
            )?;
            execute(
                tx,
                "DELETE FROM jobs WHERE id IN (SELECT id FROM jobs ORDER BY finished DESC, id LIMIT -1 OFFSET ?1)",
                [JOB_HISTORY_LIMIT],
            )
            .map(drop)
        })
    }

    /// Newest first.
    pub fn job_history(&self) -> Result<Vec<JobRecord>> {
        self.read(|c| {
            let query = "SELECT id, kind, subject, collection, outcome, started, finished FROM jobs \
                         ORDER BY finished DESC, id";
            rows(c, query, [], |r| {
                let collection: Option<[u8; 16]> = r.get(3)?;
                Ok(JobRecord {
                    id: id(r, 0, JobId)?,
                    kind: r.get(1)?,
                    subject: r.get(2)?,
                    collection: collection.map(|c| CollectionId(uuid::Uuid::from_bytes(c))),
                    outcome: r.get(4)?,
                    started: r.get(5)?,
                    finished: r.get(6)?,
                })
            })
        })
    }

    pub fn remove_job(&self, id: JobId) -> Result<()> {
        self.write(|tx| execute(tx, "DELETE FROM jobs WHERE id = ?1", [id.0.as_bytes()]).map(drop))
    }

    pub fn clear_job_history(&self) -> Result<()> {
        self.write(|tx| execute(tx, "DELETE FROM jobs", []).map(drop))
    }
}
