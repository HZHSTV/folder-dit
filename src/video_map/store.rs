//! LadybugDB adapter. The prototype controller is its sole writer.
use super::{Change, Dimension, DimensionValue, Snapshot, Video, sports_meeting};
use lbug::{Connection, Database, SystemConfig, Value};
use std::{collections::BTreeMap, path::Path};

pub struct GraphStore {
    database: Database,
}

fn string(value: &str) -> Value {
    Value::String(value.into())
}

fn execute(
    connection: &Connection<'_>,
    query: &str,
    params: Vec<(&str, Value)>,
) -> Result<(), String> {
    let mut prepared = connection.prepare(query).map_err(|e| e.to_string())?;
    connection
        .execute(&mut prepared, params)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn query(connection: &Connection<'_>, query: &str) -> Result<Vec<Vec<Value>>, String> {
    connection
        .query(query)
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())
}

fn text(value: &Value) -> Result<String, String> {
    match value {
        Value::String(value) => Ok(value.clone()),
        _ => Err("Unexpected graph string.".into()),
    }
}

fn integer(value: &Value) -> Result<i64, String> {
    match value {
        Value::Int64(value) => Ok(*value),
        _ => Err("Unexpected graph integer.".into()),
    }
}

impl GraphStore {
    /// Accept only a caller-owned path. The UI controller supplies a TempDir.
    pub fn open(path: &Path) -> Result<Self, String> {
        let new = !path.exists();
        let database = Database::new(
            path,
            SystemConfig::default()
                .buffer_pool_size(128 * 1024 * 1024)
                .max_num_threads(2)
                .max_db_size(1024 * 1024 * 1024)
                .throw_on_wal_replay_failure(true),
        )
        .map_err(|e| e.to_string())?;
        let store = Self { database };
        if new {
            store.seed()?;
        }
        Ok(store)
    }

    fn connection(&self) -> Result<Connection<'_>, String> {
        let connection = Connection::new(&self.database).map_err(|e| e.to_string())?;
        connection.set_query_timeout(3000);
        Ok(connection)
    }

    fn seed(&self) -> Result<(), String> {
        let connection = self.connection()?;
        for schema in [
            "CREATE NODE TABLE GraphMeta(id STRING, revision INT64, PRIMARY KEY(id))",
            "CREATE NODE TABLE Dimension(id STRING, name STRING, ordinal INT64, PRIMARY KEY(id))",
            "CREATE NODE TABLE DimValue(id STRING, label STRING, ordinal INT64, PRIMARY KEY(id))",
            "CREATE NODE TABLE Media(id STRING, title STRING, file_name STRING, duration INT64, PRIMARY KEY(id))",
            "CREATE REL TABLE InDimension(FROM DimValue TO Dimension)",
            "CREATE REL TABLE HasValue(FROM Media TO DimValue)",
        ] {
            query(&connection, schema)?;
        }
        query(&connection, "BEGIN TRANSACTION")?;
        let result = (|| {
            query(
                &connection,
                "CREATE (:GraphMeta {id: 'prototype-v1', revision: 1})",
            )?;
            let snapshot = sports_meeting();
            for (ordinal, dimension) in snapshot.dimensions.iter().enumerate() {
                Self::insert_dimension(
                    &connection,
                    &dimension.id,
                    &dimension.name,
                    ordinal as i64,
                )?;
                for (ordinal, value) in dimension.values.iter().enumerate() {
                    Self::insert_value(
                        &connection,
                        &dimension.id,
                        &value.id,
                        &value.label,
                        ordinal as i64,
                    )?;
                }
            }
            for video in &snapshot.videos {
                execute(
                    &connection,
                    "CREATE (:Media {id: $id, title: $title, file_name: $file, duration: $duration})",
                    vec![
                        ("id", string(&video.id)),
                        ("title", string(&video.title)),
                        ("file", string(&video.file_name)),
                        ("duration", Value::Int64(video.duration_seconds)),
                    ],
                )?;
                for values in video.assignments.values() {
                    for value in values {
                        Self::assign(&connection, &video.id, value, true)?;
                    }
                }
            }
            Ok(())
        })();
        Self::finish(&connection, result)
    }

    fn finish(connection: &Connection<'_>, result: Result<(), String>) -> Result<(), String> {
        match result {
            Ok(()) => query(connection, "COMMIT").map(|_| ()),
            Err(error) => {
                let _ = query(connection, "ROLLBACK");
                Err(error)
            }
        }
    }

    fn insert_dimension(
        connection: &Connection<'_>,
        id: &str,
        name: &str,
        ordinal: i64,
    ) -> Result<(), String> {
        execute(
            connection,
            "CREATE (:Dimension {id: $id, name: $name, ordinal: $ordinal})",
            vec![
                ("id", string(id)),
                ("name", string(name)),
                ("ordinal", Value::Int64(ordinal)),
            ],
        )
    }

    fn insert_value(
        connection: &Connection<'_>,
        dimension: &str,
        id: &str,
        label: &str,
        ordinal: i64,
    ) -> Result<(), String> {
        execute(
            connection,
            "MATCH (d:Dimension {id: $dimension}) CREATE (v:DimValue {id: $id, label: $label, ordinal: $ordinal})-[:InDimension]->(d)",
            vec![
                ("dimension", string(dimension)),
                ("id", string(id)),
                ("label", string(label)),
                ("ordinal", Value::Int64(ordinal)),
            ],
        )
    }

    fn assign(
        connection: &Connection<'_>,
        video: &str,
        value: &str,
        assigned: bool,
    ) -> Result<(), String> {
        let statement = if assigned {
            "MATCH (m:Media {id: $video}), (v:DimValue {id: $value}) MERGE (m)-[:HasValue]->(v)"
        } else {
            "MATCH (m:Media {id: $video})-[r:HasValue]->(v:DimValue {id: $value}) DELETE r"
        };
        execute(
            connection,
            statement,
            vec![("video", string(video)), ("value", string(value))],
        )
    }

    pub fn snapshot(&self) -> Result<Snapshot, String> {
        let connection = self.connection()?;
        Self::read(&connection)
    }

    fn read(connection: &Connection<'_>) -> Result<Snapshot, String> {
        let meta = query(
            connection,
            "MATCH (m:GraphMeta {id: 'prototype-v1'}) RETURN m.revision",
        )?;
        let revision = integer(
            meta.first()
                .and_then(|r| r.first())
                .ok_or("Missing prototype schema version.")?,
        )?;
        let mut dimensions = Vec::new();
        for row in query(
            connection,
            "MATCH (d:Dimension) RETURN d.id, d.name ORDER BY d.ordinal, d.id",
        )? {
            dimensions.push(Dimension {
                id: text(&row[0])?,
                name: text(&row[1])?,
                values: Vec::new(),
            });
        }
        for row in query(
            connection,
            "MATCH (v:DimValue)-[:InDimension]->(d:Dimension) RETURN d.id, v.id, v.label ORDER BY v.ordinal, v.id",
        )? {
            let id = text(&row[0])?;
            dimensions
                .iter_mut()
                .find(|d| d.id == id)
                .ok_or("Orphaned value.")?
                .values
                .push(DimensionValue {
                    id: text(&row[1])?,
                    label: text(&row[2])?,
                });
        }
        let mut videos = Vec::new();
        for row in query(
            connection,
            "MATCH (m:Media) RETURN m.id, m.title, m.file_name, m.duration ORDER BY m.id",
        )? {
            videos.push(Video {
                id: text(&row[0])?,
                title: text(&row[1])?,
                file_name: text(&row[2])?,
                duration_seconds: integer(&row[3])?,
                assignments: BTreeMap::new(),
            });
        }
        for row in query(
            connection,
            "MATCH (m:Media)-[:HasValue]->(v:DimValue)-[:InDimension]->(d:Dimension) RETURN m.id, d.id, v.id",
        )? {
            let id = text(&row[0])?;
            videos
                .iter_mut()
                .find(|v| v.id == id)
                .ok_or("Orphaned media assignment.")?
                .assignments
                .entry(text(&row[1])?)
                .or_default()
                .insert(text(&row[2])?);
        }
        Ok(Snapshot {
            revision,
            dimensions,
            videos,
        })
    }

    pub fn apply(&mut self, expected_revision: i64, change: Change) -> Result<Snapshot, String> {
        let connection = self.connection()?;
        query(&connection, "BEGIN TRANSACTION")?;
        let result = (|| {
            let snapshot = Self::read(&connection)?;
            snapshot.validate(expected_revision, &change)?;
            let revision = snapshot
                .revision
                .checked_add(1)
                .ok_or("Revision exhausted.")?;
            match change {
                Change::AddDimension { name } => Self::insert_dimension(
                    &connection,
                    &format!("custom-d{revision}"),
                    name.trim(),
                    snapshot.dimensions.len() as i64,
                )?,
                Change::AddValue { dimension, label } => Self::insert_value(
                    &connection,
                    &dimension,
                    &format!("custom-v{revision}"),
                    label.trim(),
                    snapshot
                        .dimension(&dimension)
                        .ok_or("Unknown dimension.")?
                        .values
                        .len() as i64,
                )?,
                Change::Assign {
                    video,
                    value,
                    assigned,
                    ..
                } => Self::assign(&connection, &video, &value, assigned)?,
            }
            execute(
                &connection,
                "MATCH (m:GraphMeta {id: 'prototype-v1'}) SET m.revision = $revision",
                vec![("revision", Value::Int64(revision))],
            )
        })();
        Self::finish(&connection, result)?;
        Self::read(&connection)
    }
}
