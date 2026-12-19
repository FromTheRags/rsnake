use serde::{Deserialize, Serialize};
use sled::Db;
use std::path::{Path, PathBuf};
use thiserror::Error;
use time::OffsetDateTime;
use tracing::{debug, error, info};

/// Each conversion logs its source error; the final caller logs this error
/// with its own context. No source chain or location is then needed, as log does the trace for us.
#[derive(Debug, Error)]
pub enum HighScoreError {
    #[error("Could not open high-score database {}", path.display())]
    OpenDatabase { path: PathBuf },
    #[error("Could not generate a score ID")]
    GenerateId,
    #[error("Could not read a high-score entry")]
    ReadEntry,
    #[error("Could not save score")]
    SaveScore,
    #[error("Could not trim high-score database")]
    TrimDatabase,
    #[error("Could not flush high-score database to disk")]
    FlushDatabase,
    #[error("Could not encode score: {}", source)]
    Encode {
        #[source]
        source: toml::ser::Error,
    },
    #[error("Invalid UTF-8 in stored score")]
    Utf8,
    #[error("Invalid TOML in stored score")]
    Decode,
    #[error("Invalid score key")]
    InvalidKey,
}

pub type Result<T> = std::result::Result<T, HighScoreError>;

const MAX_SCORE_ENTRIES: usize = 10;
const DB_FILE: &str = "high_scores.db";
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct HighScore {
    pub symbols: String,
    pub score: u32,
    pub speed: String,
    // snake_growth_factor is a new field that we added to the HighScore struct,
    // add a default value for backward compatibility
    #[serde(default = "default_snake_growth_factor")]
    pub snake_growth_factor: u16,
    /// UTC time of the score, stored as an RFC 3339 string. Entries written by
    /// earlier versions (with chrono) use the same format and still load.
    #[serde(with = "time::serde::rfc3339")]
    pub date: OffsetDateTime,
    pub version: String,
    // Keep the same sled ID across retries; it is not part of the stored score.
    #[serde(skip)]
    database_id: Option<u64>,
}
impl HighScore {
    #[must_use]
    pub fn new(symbols: String, score: u32, speed: String, snake_growth_factor: u16) -> Self {
        HighScore {
            symbols,
            score,
            speed,
            snake_growth_factor,
            date: OffsetDateTime::now_utc(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            database_id: None,
        }
    }
    /// The score date as `dd/mm/yyyy`, for display.
    #[must_use]
    pub fn display_date(&self) -> String {
        format!(
            "{:02}/{:02}/{}",
            self.date.day(),
            u8::from(self.date.month()),
            self.date.year()
        )
    }
}
/// Add a default value (in function because of serde) to adapt for older entries in db without `snake_growth` without breaking
const fn default_snake_growth_factor() -> u16 {
    1
}
/// # Motivation for this DB
/// To use something else than SQL DB to change ;) Top-edge DB
/// For a more rock solid DB in Rust use redb (more typed (no manuel BE management), more stable, less innovant)
/// # Strengths
/// - Sled database guarantees that its iterators, including those returned by `db.iter()` and `db.range()`,
///   will return elements in lexicographical order of their keys. (as raw byte slices)
/// - This is a fundamental feature of sled because it is built upon a $\text{Bw-Tree}$ structure, which is a type of ordered, persistent tree.
/// - The sorting is strictly lexicographical; you must ensure that multibyte numeric keys are stored in Big-Endian byte order.
/// - Big-Endian (BE): Stores the Most Significant Byte (MSB) first. This is required for correct lexicographical sorting of numbers.
/// # To explore the DB content by hands:
/// - cargo install sledcli (or use EDMA)
/// - hex or str to change the view
/// - Pairs or keys
/// # Why TOML serialisation
/// - Provide a better visualization by hands
/// - Not too much data, TOML overhead is unseen
/// - Already used for argument serialisation, avoid a new dependency
///   (and the bincode crate story is a lesson-teller)
/// - NB: on other projects with others constrains postcard,rkyv,or borsh
pub struct HighScoreManager {
    db: Db,
    path: PathBuf,
}

impl HighScoreManager {
    /// # Errors
    ///
    /// If DB reads / writes issues
    pub fn new() -> Result<Self> {
        let manager = HighScoreManager::new_with_custom_path(DB_FILE)?;
        Ok(manager)
    }
    /// # Errors
    ///
    /// If DB reads / writes issues
    pub fn new_with_custom_path<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        debug!(path = %path.display(), "Opening high-score database");
        let db = sled::open(&path).map_err(|source| {
            error!(error = %source);
            HighScoreError::OpenDatabase { path: path.clone() }
        })?;
        debug!(path = %path.display(), "High-score database opened");
        Ok(Self { db, path })
    }
    /// Save the score in the DB and then shrink the DB to `MAX_SCORE_ENTRIES`
    /// if the score is not in the best `MAX_SCORE_ENTRIES`, it will not be inserted
    /// # Errors
    ///
    /// If DB reads / writes issues
    pub fn save_score(&self, score: &mut HighScore) -> Result<Option<usize>> {
        debug!(path = %self.path.display(), score = score.score, "Saving high score");
        let encoded = toml::to_string(&score).map_err(|source| {
            //if the error log level is hard to determine locally, we can forward the underlying error
            // and let the outer scope decide which log level to use
            HighScoreError::Encode { source }
        })?;
        let rank = self.get_rank(score.score)?;
        //If the score to save is among the top ranks, we save
        if rank.is_some() {
            // 1. Calculate the score index key prefix (for sorting, so Big Endian)
            let score_key = (u32::MAX - score.score).to_be_bytes();

            // 2. Get a globally unique, monotonically increasing ID from sled (u64).
            // Keep it on the pending score so a retry cannot create a duplicate.
            let unique_id = if let Some(id) = score.database_id {
                id
            } else {
                let id = self.db.generate_id().map_err(|source| {
                    error!(path = %self.path.display(), error = %source);
                    HighScoreError::GenerateId
                })?;
                score.database_id = Some(id);
                id
            };
            let unique_id_bytes = unique_id.to_be_bytes();

            let mut final_key = score_key.to_vec();
            final_key.extend_from_slice(&unique_id_bytes);

            self.db
                .insert(&final_key, encoded.as_bytes())
                .map_err(|source| {
                    error!(path = %self.path.display(), key = ?final_key, score = score.score, error = %source);
                    HighScoreError::SaveScore
                })?;

            //Now Shrink DB
            self.shrink_db()?;
            info!(path = %self.path.display(), score = score.score, ?rank, "High score saved");
        }
        Ok(rank)
    }
    /// Shrink the DB to `MAX_SCORE_ENTRIES` size
    ///
    /// # Errors
    ///
    /// If DB reads / writes issues
    pub fn shrink_db(&self) -> Result<()> {
        debug!(path = %self.path.display(), limit = MAX_SCORE_ENTRIES, "Trimming high scores");
        let mut removed = 0;
        let mut batch = sled::Batch::default();
        for (index, item) in self.db.iter().enumerate() {
            let (key, _) = item.map_err(|source| {
                error!(path = %self.path.display(), index, error = %source);
                HighScoreError::ReadEntry
            })?;
            if index >= MAX_SCORE_ENTRIES {
                batch.remove(key);
                removed += 1;
            }
        }
        self.db.apply_batch(batch).map_err(|source| {
            error!(path = %self.path.display(), limit = MAX_SCORE_ENTRIES, error = %source);
            HighScoreError::TrimDatabase
        })?;
        debug!(path = %self.path.display(), removed, "High scores trimmed; flushing database");
        self.db.flush().map_err(|source| {
            error!(path = %self.path.display(), error = %source);
            HighScoreError::FlushDatabase
        })?;
        debug!(path = %self.path.display(), "High-score database flushed");
        Ok(())
    }

    /// # Errors
    /// Returns database read errors or invalid stored score data.
    pub fn get_top_scores(&self) -> Result<Vec<HighScore>> {
        debug!(path = %self.path.display(), "Loading top scores");
        let scores = self
            .db
            .iter()
            .take(MAX_SCORE_ENTRIES)
            .enumerate()
            .map(|(index, item)| {
                let (key, value) = item.map_err(|source| {
                    error!(path = %self.path.display(), index, error = %source);
                    HighScoreError::ReadEntry
                })?;
                let text = std::str::from_utf8(&value).map_err(|source| {
                    error!(path = %self.path.display(), ?key, data = ?value, error = %source);
                    HighScoreError::Utf8
                })?;
                toml::from_str(text).map_err(|source| {
                    error!(path = %self.path.display(), ?key, data = ?text, error = %source);
                    HighScoreError::Decode
                })
            })
            .collect::<Result<Vec<HighScore>>>()?;
        debug!(path = %self.path.display(), count = scores.len(), "Top scores loaded");
        Ok(scores)
    }
    /// Get the rank of the score submitted among the `MAX_SCORE_ENTRIES`
    /// Use the Sled lexicographic order to have it free
    /// # Errors
    ///
    /// If DB reads / writes issues
    pub fn get_rank(&self, player_score_value: u32) -> Result<Option<usize>> {
        let mut rank = 1;
        let logic = |rank: &usize| {
            //Check we save only up to MAX_SCORE_ENTRIES score
            if *rank <= MAX_SCORE_ENTRIES {
                info!(
                    Ranked = rank,
                    PlayerScore = player_score_value,
                    "Player score is in the top 10 scores ! "
                );
                return Ok(Some(*rank));
            }
            info!(
                PlayerScore = player_score_value,
                "Player score is not in the top 10 scores ! "
            );
            Ok(None)
        };
        // We iterate on our sled DB, which is lexicography sorted, so we iterated by top score
        // to bottom score :)
        for (index, item) in self.db.iter().enumerate() {
            let (key, _value) = item.map_err(|source| {
                error!(path = %self.path.display(), index, error = %source);
                HighScoreError::ReadEntry
            })?;
            // Key 4 first bytes is the score saved as (u32::MAX - score)
            if key.len() < 4 {
                return Err(HighScoreError::InvalidKey);
            }
            let current_key_score_bytes = [key[0], key[1], key[2], key[3]];
            let current_key_score = u32::MAX - u32::from_be_bytes(current_key_score_bytes);
            debug!(current_key_score, "Current key score with rank:{}", rank);
            // We found the ranking! (as we compare from top score to bottom)
            if player_score_value >= current_key_score {
                return logic(&rank);
            }
            rank += 1;
        }
        //In case we do not have all entry fulfilled, any score will be saved, even if superior to none
        logic(&rank)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn sources_are_logged_only_at_conversion() {
        use std::io::{Read, Seek, SeekFrom};

        let dir = tempdir().unwrap();
        let blocked_path = dir.path().join("not_a_directory");
        std::fs::write(&blocked_path, "blocked").unwrap();
        let manager = HighScoreManager::new_with_custom_path(dir.path().join("scores")).unwrap();
        manager.db.insert(b"x", &[255]).unwrap();
        let mut log_file = tempfile::tempfile().unwrap();
        let writer = log_file.try_clone().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_max_level(tracing::Level::ERROR)
            .with_writer(move || writer.try_clone().unwrap())
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            let Err(error) = HighScoreManager::new_with_custom_path(&blocked_path) else {
                panic!("expected an open error");
            };
            assert!(
                matches!(&error, HighScoreError::OpenDatabase { path } if path == &blocked_path)
            );
            assert!(std::error::Error::source(&error).is_none());
            // Simulate final handling: only this level logs the current error.
            error!(error = %error, "High-score menu unavailable");
            // Validation has no source to log; save_score only propagates it.
            let error = manager
                .save_score(&mut HighScore::new("S".into(), 100, "Normal".into(), 1))
                .unwrap_err();
            assert!(matches!(error, HighScoreError::InvalidKey));
            let error = manager.get_top_scores().unwrap_err();
            assert!(matches!(error, HighScoreError::Utf8));
            assert!(std::error::Error::source(&error).is_none());
        });

        log_file.seek(SeekFrom::Start(0)).unwrap();
        let mut log = String::new();
        log_file.read_to_string(&mut log).unwrap();
        assert_eq!(log.matches("ERROR").count(), 3, "{log}");
        assert_eq!(
            log.matches("Could not open high-score database").count(),
            1,
            "{log}"
        );
        assert!(!log.contains("Invalid score key"));
        assert!(!log.contains("Invalid UTF-8 in stored score"));
        assert!(log.contains(&blocked_path.display().to_string()));
        assert!(log.contains("data=[255]"));
        assert!(log.contains("invalid utf-8 sequence"));
        assert!(!log.contains("Caused by:"));
    }

    #[test]
    fn retry_after_partial_save_does_not_duplicate_score() {
        let dir = tempdir().unwrap();
        let mut score = HighScore::new("S".into(), 100, "Normal".into(), 1);
        {
            let manager = HighScoreManager::new_with_custom_path(dir.path()).unwrap();
            // Simulate an insert that succeeded before a later operation failed.
            let mut key = (u32::MAX - score.score).to_be_bytes().to_vec();
            let id = manager.db.generate_id().unwrap();
            score.database_id = Some(id);
            key.extend_from_slice(&id.to_be_bytes());
            manager
                .db
                .insert(key, toml::to_string(&score).unwrap().as_bytes())
                .unwrap();
            assert_eq!(manager.save_score(&mut score).unwrap(), Some(1));
            assert_eq!(manager.save_score(&mut score).unwrap(), Some(1));
        }
        let manager = HighScoreManager::new_with_custom_path(dir.path()).unwrap();
        assert_eq!(manager.get_top_scores().unwrap().len(), 1);
    }

    #[test]
    fn distinct_scores_use_monotonic_ids_even_with_identical_timestamps() {
        let dir = tempdir().unwrap();
        let manager = HighScoreManager::new_with_custom_path(dir.path()).unwrap();
        let mut first = HighScore::new("S".into(), 100, "Normal".into(), 1);
        let mut second = first.clone();
        manager.save_score(&mut first).unwrap();
        manager.save_score(&mut second).unwrap();
        assert!(first.database_id.unwrap() < second.database_id.unwrap());
        assert_eq!(manager.get_top_scores().unwrap().len(), 2);
    }

    #[test]
    fn invalid_data_returns_typed_errors() {
        let dir = tempdir().unwrap();
        let manager = HighScoreManager::new_with_custom_path(dir.path()).unwrap();
        manager.db.insert(b"x", &[255]).unwrap();
        assert!(matches!(
            manager.get_rank(100),
            Err(HighScoreError::InvalidKey)
        ));
        assert!(matches!(
            manager.get_top_scores(),
            Err(HighScoreError::Utf8)
        ));
        manager.db.insert(b"x", b"invalid toml").unwrap();
        assert!(matches!(
            manager.get_top_scores(),
            Err(HighScoreError::Decode)
        ));
    }

    #[test]
    fn open_can_be_retried_after_fixing_the_path() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("scores");
        std::fs::write(&path, "not a directory").unwrap();
        assert!(matches!(
            HighScoreManager::new_with_custom_path(&path),
            Err(HighScoreError::OpenDatabase { path: error_path }) if error_path == path
        ));
        std::fs::remove_file(&path).unwrap();
        let manager = HighScoreManager::new_with_custom_path(&path).unwrap();
        manager
            .save_score(&mut HighScore::new("S".into(), 100, "Normal".into(), 1))
            .unwrap();
        assert_eq!(manager.get_top_scores().unwrap().len(), 1);
    }

    #[test]
    fn test_high_score_save_and_load() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_high_scores.db");
        let manager = HighScoreManager::new_with_custom_path(db_path).unwrap();

        let mut score = HighScore::new("🐍•".to_string(), 100, "Normal".into(), 2);

        manager.save_score(&mut score).unwrap();

        let top_scores = manager.get_top_scores().unwrap();
        assert_eq!(top_scores.len(), 1);
        assert_eq!(top_scores[0].score, 100);
        assert_eq!(top_scores[0].symbols, "🐍•");
        assert_eq!(top_scores[0].snake_growth_factor, 2);
    }

    #[test]
    fn test_old_high_score_defaults_growth_factor() {
        let score = HighScore::new("🐍•".to_string(), 100, "Normal".into(), 2);
        let legacy_toml = toml::to_string(&score)
            .unwrap()
            .lines()
            .filter(|line| !line.starts_with("snake_growth_factor"))
            .collect::<Vec<_>>()
            .join("\n");

        let loaded: HighScore = toml::from_str(&legacy_toml).unwrap();
        assert_eq!(loaded.snake_growth_factor, 1);
    }

    #[test]
    fn score_saved_by_chrono_version_still_loads() {
        // Exact shape chrono 0.4 (serde feature) wrote for `DateTime<Utc>`,
        // including Windows' 7-digit sub-second precision.
        let legacy_toml = r#"
symbols = "S"
score = 42
speed = "Normal"
snake_growth_factor = 1
date = "2025-03-07T18:04:05.1234567Z"
version = "0.4.3"
"#;
        let loaded: HighScore = toml::from_str(legacy_toml).unwrap();
        assert_eq!(loaded.display_date(), "07/03/2025");
        assert_eq!(loaded.date.hour(), 18);
        assert_eq!(loaded.date.nanosecond(), 123_456_700);
    }

    #[test]
    fn date_round_trips_through_toml() {
        let score = HighScore::new("S".into(), 1, "Normal".into(), 1);
        let encoded = toml::to_string(&score).unwrap();
        assert!(encoded.contains("date = \""), "{encoded}");
        let loaded: HighScore = toml::from_str(&encoded).unwrap();
        assert_eq!(loaded.date, score.date);
    }

    #[test]
    fn test_ranking() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test_rank.db");
        let manager = HighScoreManager::new_with_custom_path(db_path).unwrap();

        let scores = vec![200, 50, 100];
        for s in scores {
            manager
                .save_score(&mut HighScore::new(
                    "S".to_string(),
                    s,
                    "Normal 🐢".into(),
                    1,
                ))
                .unwrap();
        }

        assert_eq!(manager.get_rank(250).unwrap(), Some(1));
        assert_eq!(manager.get_rank(200).unwrap(), Some(1));
        assert_eq!(manager.get_rank(150).unwrap(), Some(2));
        assert_eq!(manager.get_rank(100).unwrap(), Some(2));
        assert_eq!(manager.get_rank(75).unwrap(), Some(3));
        assert_eq!(manager.get_rank(50).unwrap(), Some(3));
        assert_eq!(manager.get_rank(10).unwrap(), Some(4));
    }

    #[test]
    fn test_encode_error_display_includes_source() {
        struct FailingSerialize;
        impl serde::Serialize for FailingSerialize {
            fn serialize<S: serde::Serializer>(
                &self,
                _serializer: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                use serde::ser::Error;
                Err(S::Error::custom("forced serialization failure"))
            }
        }

        let err = toml::to_string(&FailingSerialize).unwrap_err();
        let high_score_err = HighScoreError::Encode { source: err };
        let display = format!("{high_score_err}");
        assert!(display.starts_with("Could not encode score: "));
        assert!(display.contains("forced serialization failure"));
        assert!(std::error::Error::source(&high_score_err).is_some());
    }
}
