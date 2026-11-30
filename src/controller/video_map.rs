//! Shared project map sessions and an isolated demo, coordinated off the UI thread.
#[cfg(any(feature = "video-map-prototype", test))]
use folder::video_map::store::GraphStore;
use folder::video_map::{Change, Snapshot};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

struct Worker {
    stop: Arc<AtomicBool>,
    join: JoinHandle<()>,
}

// Keep join handles after a window closes. The native host drains them when its
// graph-aware Quit action runs, before the platform terminates the process.
static WORKERS: Mutex<Vec<Worker>> = Mutex::new(Vec::new());

struct Completion(Arc<AtomicBool>);
impl Drop for Completion {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Clone)]
pub(crate) struct MapDragSource {
    pub video: String,
    pub generation: u64,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MapSearchRequest {
    pub serial: u64,
    pub generation: u64,
    pub revision: String,
    pub query: String,
}

pub(crate) struct MapSearchResult {
    pub request: MapSearchRequest,
    pub matches: Result<HashSet<String>, String>,
}

enum MapRequest {
    Search(MapSearchRequest),
    Reclassify(MapDragSource, Vec<(String, Option<u64>)>),
    Edit(i64, Change),
    Select(i64, String),
}

pub(crate) struct MapUpdate {
    pub snapshot: Result<Snapshot, String>,
    pub project: Option<serde_json::Value>,
    /// None denotes a background refresh, not an acknowledgement of a UI edit.
    pub command_result: Option<Result<(), String>>,
}

impl MapUpdate {
    #[cfg(all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    ))]
    fn project(
        context: &mut serde_json::Value,
        latest: Option<serde_json::Value>,
        command_result: Option<Result<(), String>>,
    ) -> Option<Self> {
        if let Some(latest) = latest {
            *context = latest;
        } else if command_result.is_none() {
            return None;
        }
        Some(Self {
            snapshot: Ok(project_snapshot(context)),
            project: Some(context.clone()),
            command_result,
        })
    }

    #[cfg(any(feature = "video-map-prototype", test))]
    fn demo(snapshot: Result<Snapshot, String>, completed: bool) -> Self {
        let command_result = completed.then(|| snapshot.as_ref().map(|_| ()).map_err(Clone::clone));
        Self {
            snapshot,
            project: None,
            command_result,
        }
    }
}

pub(crate) struct VideoMapController {
    project: bool,
    commands: SyncSender<MapRequest>,
    pub events: Receiver<MapUpdate>,
    pub searches: Receiver<MapSearchResult>,
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
}

impl VideoMapController {
    #[cfg(any(feature = "video-map-prototype", test))]
    pub fn start() -> Result<Self, String> {
        let (commands, requests) = mpsc::sync_channel::<MapRequest>(8);
        let (updates, events) = mpsc::channel();
        let (_, searches) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let completion = Completion(Arc::clone(&finished));
        let stopping = Arc::clone(&stop);
        let join = thread::Builder::new()
            .name("video-map-graph".into())
            .spawn(move || {
                let _completion = completion;
                let result = (|| -> Result<(), String> {
                    let directory = tempfile::Builder::new()
                        .prefix("folder-video-map-")
                        .tempdir()
                        .map_err(|e| e.to_string())?;
                    let mut graph = GraphStore::open(&directory.path().join("meeting.lbug"))?;
                    // graph drops before directory, including on all error paths.
                    let connected = updates
                        .send(MapUpdate::demo(graph.snapshot(), false))
                        .is_ok();
                    while connected && !stopping.load(Ordering::Acquire) {
                        match requests.recv_timeout(Duration::from_millis(40)) {
                            Ok(MapRequest::Edit(revision, change)) => {
                                if stopping.load(Ordering::Acquire) {
                                    break;
                                }
                                if updates
                                    .send(MapUpdate::demo(graph.apply(revision, change), true))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(
                                MapRequest::Select(_, _)
                                | MapRequest::Reclassify(_, _)
                                | MapRequest::Search(_),
                            ) => {}
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    drop(graph);
                    directory.close().map_err(|e| e.to_string())
                })();
                if let Err(error) = result
                    && updates
                        .send(MapUpdate::demo(Err(error.clone()), false))
                        .is_err()
                {
                    eprintln!("Video Map worker: {error}");
                }
            })
            .map_err(|e| e.to_string())?;
        let mut workers = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        let mut active = Vec::new();
        for worker in workers.drain(..) {
            if worker.join.is_finished() {
                let _ = worker.join.join();
            } else {
                active.push(worker);
            }
        }
        active.push(Worker {
            stop: Arc::clone(&stop),
            join,
        });
        *workers = active;
        Ok(Self {
            project: false,
            commands,
            events,
            searches,
            stop,
            finished,
        })
    }

    pub fn is_project(&self) -> bool {
        self.project
    }
    pub fn select(&self, revision: i64, id: String) -> Result<(), String> {
        if self.is_project() {
            self.commands
                .try_send(MapRequest::Select(revision, id))
                .map_err(|_| "Video Map is busy".to_string())?;
        }
        Ok(())
    }

    #[cfg(all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    ))]
    pub fn start_project(client: crate::browser::native::NativeClient) -> Result<Self, String> {
        use serde_json::{Value, json};
        let (commands, requests) = mpsc::sync_channel::<MapRequest>(8);
        let (updates, events) = mpsc::channel();
        let (search_results, searches) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let completion = Completion(Arc::clone(&finished));
        let stopping = Arc::clone(&stop);
        let join = thread::Builder::new().name("project-video-map".into()).spawn(move || {
            let _completion = completion;
            let mut context = Value::Null;
            let mut last = None;
            while !stopping.load(Ordering::Acquire) && !client.stopped() {
                let mut search_result = None;
                let result = match requests.recv_timeout(Duration::from_millis(100)) {
                    Ok(MapRequest::Search(request)) => {
                        // Map search projects this client's graph and never enters
                        // the command acknowledgement or selection path.
                        let state = &context["state"];
                        let matches = if state["projectGeneration"].as_u64() == Some(request.generation)
                            && state["mapRevision"].as_str() == Some(&request.revision) {
                            client.search_video_map(&request.query, request.generation, &request.revision)
                                .map(|indices| matched_media_ids(state, indices))
                        } else {
                            Err(crate::model::STALE_MAP_SEARCH.to_string())
                        };
                        search_result = Some(MapSearchResult { request, matches });
                        None
                    }
                    Ok(request) => {
                        let command = (|| -> Result<Value, String> {
                            let state = &context["state"];
                            match request {
                                MapRequest::Search(_) => unreachable!(),
                                MapRequest::Select(revision, id) => {
                                    if revision != context["stateRevision"].as_i64().unwrap_or(0) { return Err("The project changed; select the video again".into()); }
                                    let item = state["items"].as_array().into_iter().flatten().find(|v| media_key(v) == id).ok_or("Video no longer exists")?;
                                    Ok(json!({"type":"select","index":item["index"],"previewPaused":true}))
                                }
                                MapRequest::Reclassify(source, assignments) => {
                                    let item = state["items"].as_array().into_iter().flatten().find(|v| media_key(v) == source.video).ok_or("Video no longer exists")?;
                                    Ok(json!({"type":"map_reclassify","projectGeneration":source.generation,
                                        "expectedRevision":source.revision,"index":item["index"],"mediaId":item["mediaId"],"assignments":assignments}))
                                }
                                MapRequest::Edit(revision, change) => {
                                    if revision != context["stateRevision"].as_i64().unwrap_or(0) { return Err("The project changed; try again".into()); }
                                    match change {
                                        Change::AddDimension { name } => Ok(json!({"type":"save_dimension","id":null,"name":name,"order":state["dimensions"].as_array().map_or(0, Vec::len),"expectedRevision":state["rulesRevision"]})),
                                        Change::AddValue { dimension, label } => Ok(json!({"type":"save_rule","expectedRevision":state["rulesRevision"],"rule":{"id":0,"tree":dimension,"name":label,"parent":null,"shortcut":null,"order":state["rules"].as_array().map_or(0, Vec::len),"ignoreShortMedia":null}})),
                                        Change::Assign { video, dimension, value, assigned } => {
                                            let selected = state["items"].as_array().into_iter().flatten().find(|v| v["index"] == state["selected"]).ok_or("Select a video first")?;
                                            if media_key(selected) != video { return Err("Selection changed; select the video again".into()); }
                                            if assigned { Ok(json!({"type":"apply_tag","id":value.parse::<u64>().map_err(|e| e.to_string())?})) }
                                            else { Ok(json!({"type":"clear_tag","tree":dimension})) }
                                        }
                                    }
                                }
                            }
                        })();
                        Some(command.and_then(|command| client.command(command, &context)))
                    }
                    // An idle timeout still falls through to snapshot publication:
                    // the first frame and Preview edits need no map command.
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                // Reuse the displayed context to acknowledge a command when
                // the host's map and command revisions have not changed.
                let latest = client.snapshot(last).map(|(revision, snapshot)| {
                    last = Some(revision);
                    snapshot
                });
                if let Some(update) = MapUpdate::project(&mut context, latest, result)
                    && updates.send(update).is_err()
                {
                    break;
                }
                if let Some(result) = search_result
                    && context["state"]["projectGeneration"].as_u64() == Some(result.request.generation)
                    && context["state"]["mapRevision"].as_str() == Some(&result.request.revision)
                    && search_results.send(result).is_err()
                {
                    break;
                }
            }
        }).map_err(|e| e.to_string())?;
        WORKERS.lock().unwrap().push(Worker {
            stop: Arc::clone(&stop),
            join,
        });
        Ok(Self {
            project: true,
            commands,
            events,
            searches,
            stop,
            finished,
        })
    }

    pub fn reclassify(
        &self,
        source: MapDragSource,
        assignments: Vec<(String, Option<u64>)>,
    ) -> Result<(), String> {
        self.commands
            .try_send(MapRequest::Reclassify(source, assignments))
            .map_err(|_| "Video Map is busy".to_string())
    }

    pub fn search(&self, request: MapSearchRequest) -> Result<bool, String> {
        match self.commands.try_send(MapRequest::Search(request)) {
            Ok(()) => Ok(true),
            Err(mpsc::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::TrySendError::Disconnected(_)) => Err("The graph worker stopped.".into()),
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    pub fn apply(&self, revision: i64, change: Change) -> Result<(), String> {
        self.commands
            .try_send(MapRequest::Edit(revision, change))
            .map_err(|_| "Graph worker is busy or has stopped.".into())
    }
}

impl Drop for VideoMapController {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Run on a background executor before native quit; never block rendering.
pub(crate) fn shutdown() {
    let workers = std::mem::take(&mut *WORKERS.lock().unwrap_or_else(|e| e.into_inner()));
    for worker in &workers {
        worker.stop.store(true, Ordering::Release);
    }
    for worker in workers {
        let _ = worker.join.join();
    }
}

#[cfg(all(
    feature = "gpui-desktop",
    any(target_os = "macos", target_os = "windows")
))]
fn media_key(item: &serde_json::Value) -> String {
    item["mediaId"]
        .as_u64()
        .map(|id| format!("media:{id}"))
        .unwrap_or_else(|| format!("index:{}", item["index"]))
}

#[cfg(all(
    feature = "gpui-desktop",
    any(target_os = "macos", target_os = "windows")
))]
fn matched_media_ids(state: &serde_json::Value, indices: Vec<usize>) -> HashSet<String> {
    let indices: HashSet<_> = indices.into_iter().collect();
    state["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            item["mediaType"] == "video"
                && item["index"]
                    .as_u64()
                    .is_some_and(|index| indices.contains(&(index as usize)))
        })
        .map(media_key)
        .collect()
}

#[cfg(all(
    feature = "gpui-desktop",
    any(target_os = "macos", target_os = "windows")
))]
fn project_snapshot(envelope: &serde_json::Value) -> Snapshot {
    use folder::video_map::{Dimension, DimensionValue, Video};
    use serde_json::Value;
    fn dimension_values(state: &Value, dimension: &Value) -> Vec<DimensionValue> {
        fn append(rules: &[&Value], parent: &Value, path: &str, values: &mut Vec<DimensionValue>) {
            for rule in rules.iter().filter(|r| &r["parent"] == parent) {
                let id = rule["id"].to_string();
                if values.iter().any(|value| value.id == id) {
                    continue;
                }
                let name = rule["name"].as_str().unwrap_or_default();
                let label = if path.is_empty() {
                    name.into()
                } else {
                    format!("{path} / {name}")
                };
                values.push(DimensionValue {
                    id,
                    label: label.clone(),
                });
                append(rules, &rule["id"], &label, values);
            }
        }
        let mut rules = state["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|rule| rule["tree"] == dimension["id"])
            .collect::<Vec<_>>();
        rules.sort_by_key(|rule| (rule["order"].as_u64(), rule["id"].as_u64()));
        let mut values = Vec::new();
        append(&rules, &Value::Null, "", &mut values);
        values
    }
    let state = &envelope["state"];
    Snapshot {
        revision: envelope["stateRevision"].as_i64().unwrap_or(0),
        dimensions: state["dimensions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| Dimension {
                id: d["id"].as_str().unwrap_or_default().into(),
                name: d["name"].as_str().unwrap_or_default().into(),
                values: dimension_values(state, d),
            })
            .collect(),
        videos: state["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["mediaType"] == "video")
            .map(|v| Video {
                id: media_key(v),
                title: v["displayLabel"]
                    .as_str()
                    .or_else(|| v["name"].as_str())
                    .unwrap_or_default()
                    .into(),
                file_name: v["path"].as_str().unwrap_or_default().into(),
                duration_seconds: v["duration"].as_f64().unwrap_or(0.).round() as i64,
                assignments: v["assignments"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter_map(|(dim, ids)| {
                        ids.as_array()
                            .and_then(|ids| ids.last())
                            .and_then(Value::as_u64)
                            .map(|id| {
                                (
                                    dim.clone(),
                                    std::collections::BTreeSet::from([id.to_string()]),
                                )
                            })
                    })
                    .collect(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    ))]
    #[test]
    fn project_commands_acknowledge_unchanged_snapshots_and_allow_retries() {
        use serde_json::{Value, json};

        let displayed = json!({"stateRevision": 7, "state": {"selected": 2}});
        let mut context = Value::Null;
        let initial = MapUpdate::project(&mut context, Some(displayed.clone()), None).unwrap();
        assert!(initial.command_result.is_none());
        assert!(MapUpdate::project(&mut context, None, None).is_none());

        let error = Err("The project changed; try again".to_string());
        let rejected = MapUpdate::project(&mut context, None, Some(error.clone())).unwrap();
        assert_eq!(rejected.command_result, Some(error));
        assert_eq!(rejected.snapshot.unwrap().revision, 7);
        assert_eq!(rejected.project.as_ref(), Some(&displayed));

        let unchanged = MapUpdate::project(&mut context, None, Some(Ok(()))).unwrap();
        assert_eq!(unchanged.command_result, Some(Ok(())));
        assert_eq!(unchanged.project.as_ref(), Some(&displayed));

        let selected = json!({"stateRevision": 8, "state": {"selected": 3}});
        let retry = MapUpdate::project(&mut context, Some(selected.clone()), Some(Ok(()))).unwrap();
        assert_eq!(retry.command_result, Some(Ok(())));
        assert_eq!(retry.snapshot.unwrap().revision, 8);
        assert_eq!(retry.project.as_ref(), Some(&selected));
        assert_eq!(context, selected);
    }

    #[cfg(all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    ))]
    #[test]
    fn project_groups_follow_rule_order_and_hierarchy_instead_of_media_order() {
        use serde_json::json;
        let snapshot = project_snapshot(&json!({"stateRevision":7,"state":{
            "dimensions":[{"id":"category","name":"Sport"}],
            "rules":[
                {"id":1,"tree":"category","name":"Swimming","parent":null,"order":1},
                {"id":2,"tree":"category","name":"100m","parent":3,"order":0},
                {"id":3,"tree":"category","name":"Running","parent":null,"order":0}
            ],
            "items":[
                {"index":0,"mediaId":10,"mediaType":"video","assignments":{}},
                {"index":1,"mediaId":11,"mediaType":"video","assignments":{"category":[1]}},
                {"index":2,"mediaId":12,"mediaType":"video","assignments":{"category":[3,2]}},
                {"index":3,"mediaId":13,"mediaType":"video","assignments":{"category":[3]}}
            ]
        }}));
        assert_eq!(
            snapshot.dimensions[0]
                .values
                .iter()
                .map(|v| v.label.as_str())
                .collect::<Vec<_>>(),
            ["Running", "Running / 100m", "Swimming"]
        );
        let tree = snapshot.tree(&["category".into()]).unwrap();
        assert_eq!(
            tree.children
                .iter()
                .map(|node| node.key.as_str())
                .collect::<Vec<_>>(),
            [
                "root/category/3",
                "root/category/2",
                "root/category/1",
                "root/category/~missing"
            ]
        );
    }

    #[cfg(all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    ))]
    #[test]
    fn map_search_converts_original_indices_to_existing_video_ids() {
        let state = serde_json::json!({"items":[
            {"index":9,"mediaId":81,"mediaType":"video"},
            {"index":3,"mediaId":27,"mediaType":"image"},
            {"index":5,"mediaId":null,"mediaType":"video"}
        ]});
        assert_eq!(
            matched_media_ids(&state, vec![5, 3, 9, 6, 5]),
            HashSet::from(["media:81".to_string(), "index:5".to_string()])
        );
    }

    #[test]
    fn isolated_worker_applies_edits_and_joins() {
        let controller = VideoMapController::start().unwrap();
        let initial = controller
            .events
            .recv_timeout(Duration::from_secs(30))
            .unwrap();
        assert!(initial.command_result.is_none());
        let snapshot = initial.snapshot.unwrap();
        controller
            .apply(
                snapshot.revision,
                Change::AddDimension {
                    name: "Team".into(),
                },
            )
            .unwrap();
        let next = controller
            .events
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert_eq!(next.command_result, Some(Ok(())));
        assert_eq!(
            next.snapshot.unwrap().dimensions.last().unwrap().name,
            "Team"
        );
        controller
            .apply(
                snapshot.revision,
                Change::AddDimension {
                    name: "Stale draft".into(),
                },
            )
            .unwrap();
        let rejected = controller
            .events
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert!(rejected.command_result.unwrap().is_err());
        assert!(rejected.snapshot.is_err());
        controller.stop();
        shutdown();
        assert!(controller.is_finished());
        drop(controller);
        assert!(WORKERS.lock().unwrap().is_empty());
    }
}
