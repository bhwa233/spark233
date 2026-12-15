use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_INSUFFICIENT_BUFFER, ERROR_PIPE_BUSY, HANDLE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Pipes::{
    GetNamedPipeServerProcessId, PeekNamedPipe, WaitNamedPipeW,
};
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath};
use windows_sys::core::w;

const PIPE: &str = r"\\.\pipe\pane-traffic-v1";
const SERVICE: *const u16 = w!("PaneTraffic");
// The PaneTraffic client uses a 500 ms connect budget and a 64 KiB response frame.
const CONNECT_MS: u32 = 500;
const RESPONSE_LIMIT: usize = 65_536;
const RESPONSE_BUDGET: Duration = Duration::from_secs(2);
static INSTALLATION: Mutex<()> = Mutex::new(());

pub fn is_missing(error: &io::Error) -> bool {
    error.raw_os_error()
        == Some(windows_sys::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST as i32)
}

pub fn install() -> io::Result<()> {
    let _installation = INSTALLATION
        .try_lock()
        .map_err(|_| io::Error::other("Traffic service installation is already in progress"))?;
    let executable = std::env::current_exe()?;
    let helper = executable
        .with_file_name("TrafficService")
        .join("Pane.TrafficSetup.exe");
    let result = Command::new(helper)
        .arg("--install-interactive")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(
                    error.kind(),
                    "The traffic service setup is missing from this package",
                )
            } else {
                error
            }
        })?;
    match result.status.code() {
        Some(0) => Ok(()),
        Some(3) => Err(io::Error::other(
            "Traffic service setup requires a trusted release signature",
        )),
        Some(6) => Err(io::Error::other(
            "Use the same Windows account to install the traffic service",
        )),
        Some(code) if code == ERROR_CANCELLED as i32 => Err(io::Error::other(
            "Traffic service installation was cancelled",
        )),
        _ => {
            let detail = String::from_utf8_lossy(&result.stderr);
            let detail = detail.trim();
            if detail.is_empty() {
                Err(io::Error::other(format!(
                    "Traffic service setup failed ({})",
                    result.status
                )))
            } else {
                Err(io::Error::other(detail.to_owned()))
            }
        }
    }
}

pub fn status() -> io::Result<bool> {
    let mut pipe = connect()?;
    let reply = request(&mut pipe, "status", json!({}))?;
    reply
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| invalid("The traffic status is missing collection state"))
}

pub struct ProcessRate {
    pub instances: Vec<(u32, u64)>,
    pub id: String,
    pub name: String,
    pub pid: u64,
    pub image_path: Option<String>,
    pub download: Option<f64>,
    pub upload: Option<f64>,
    pub app_run: Option<AppRun>,
    pub instance_id: String,
}

pub struct AppRun {
    pub received: u64,
    pub sent: u64,
    pub partial: bool,
    pub members: u64,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RankingMode {
    #[default]
    Rate,
    AppRun,
}

#[cfg(test)]
impl RankingMode {
    fn query(self) -> &'static str {
        match self {
            Self::Rate => "rate",
            Self::AppRun => "app-run",
        }
    }
}

pub enum Control {
    Stop,
    Ranking(RankingMode),
}

pub struct Snapshot {
    pub rows: Vec<ProcessRate>,
    pub quality: String,
    pub mode: RankingMode,
}

pub fn monitor(
    mode: RankingMode,
) -> io::Result<(
    std::sync::mpsc::Sender<Control>,
    async_channel::Receiver<io::Result<Snapshot>>,
)> {
    let (stop, stopping) = std::sync::mpsc::channel();
    let (samples, updates) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("pane-process-traffic".into())
        .spawn(move || {
            if let Err(error) = monitor_worker(&stopping, &samples, mode) {
                let _ = samples.try_send(Err(error));
            }
        })?;
    Ok((stop, updates))
}

fn monitor_worker(
    stopping: &std::sync::mpsc::Receiver<Control>,
    samples: &async_channel::Sender<io::Result<Snapshot>>,
    mut mode: RankingMode,
) -> io::Result<()> {
    let mut pipe = connect()?;
    let status = request(&mut pipe, "status", json!({}))?;
    if status.get("enabled").and_then(Value::as_bool) != Some(true) {
        return Err(io::Error::other("Process collection is disabled"));
    }
    let lease = request(&mut pipe, "lease.acquire", json!({}))?;
    let generation = lease
        .get("generation")
        .and_then(Value::as_i64)
        .ok_or_else(|| invalid("Traffic lease has no generation"))?;
    let epoch = lease
        .get("collectorEpoch")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("Traffic lease has no collector epoch"))?;
    let fields = json!({ "generation": generation, "collectorEpoch": epoch });
    let mut renewed_at = Instant::now();
    let stream = (|| {
        loop {
            // Match the existing five-second renewal interval for an own lease.
            if renewed_at.elapsed() >= Duration::from_secs(5) {
                request(&mut pipe, "lease.renew", fields.clone())?;
                renewed_at = Instant::now();
            }
            let snapshot = read_snapshot(&mut pipe)?;
            if samples
                .try_send(Ok(parse_snapshot(&snapshot, mode)?))
                .is_err()
            {
                return Ok(());
            }
            match stopping.recv_timeout(crate::traffic::INTERVAL) {
                Ok(Control::Ranking(updated)) => mode = updated,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Ok(Control::Stop) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Ok(());
                }
            }
        }
    })();
    let released = request(&mut pipe, "lease.release", fields).map(|_| ());
    stream.and(released)
}

fn read_snapshot(pipe: &mut File) -> io::Result<Value> {
    // snapshot.ranking returns a bounded preview. The snapshot operation
    // keeps one service-side snapshot across cursor requests.
    let mut snapshot = request(pipe, "snapshot", json!({}))?;
    while let Some(cursor) = snapshot["nextCursor"].as_str() {
        let mut page = request(pipe, "snapshot", json!({"cursor":cursor}))?;
        if page["snapshotId"] != snapshot["snapshotId"]
            || page["collectorEpoch"] != snapshot["collectorEpoch"]
        {
            return Err(invalid("Traffic snapshot changed between pages"));
        }
        let rows = page["processes"]
            .as_array_mut()
            .ok_or_else(|| invalid("Traffic page has no process list"))?;
        snapshot["processes"]
            .as_array_mut()
            .ok_or_else(|| invalid("Traffic snapshot has no process list"))?
            .append(rows);
        snapshot["nextCursor"] = page["nextCursor"].take();
    }
    Ok(snapshot)
}

fn parse_snapshot(snapshot: &Value, mode: RankingMode) -> io::Result<Snapshot> {
    let mut rows = Vec::new();
    let quality = snapshot["quality"]["state"]
        .as_str()
        .ok_or_else(|| invalid("Traffic snapshot has no quality state"))?;
    if snapshot["collecting"].as_bool() == Some(true) {
        let processes = snapshot["processes"]
            .as_array()
            .ok_or_else(|| invalid("Traffic snapshot has no process list"))?;
        for process in processes {
            let id = process["processInstanceId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| invalid("Traffic row has no process identity"))?;
            let pid = process["pid"]
                .as_u64()
                .ok_or_else(|| invalid("Traffic row has no PID"))?;
            let name = process["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .map_or_else(|| format!("PID {pid}"), str::to_owned);
            let rate = |key: &str| {
                process[key]
                    .as_f64()
                    .filter(|value| value.is_finite() && *value >= 0.)
            };
            let (download, upload) = (rate("rxBytesPerSec"), rate("txBytesPerSec"));
            let members = process["appRunMemberCount"].as_u64().unwrap_or(1);
            let app_run = match process["appRunCoverage"].as_str() {
                Some(coverage @ ("complete" | "gap")) => {
                    let bytes = |field: &str| {
                        process[field]
                            .as_str()
                            .and_then(|value| value.parse().ok())
                            .ok_or_else(|| invalid("Invalid application traffic total"))
                    };
                    Some(AppRun {
                        received: bytes("appRunRxBytes")?,
                        sent: bytes("appRunTxBytes")?,
                        partial: coverage == "gap",
                        members,
                    })
                }
                _ => None,
            };
            if download.is_some() || upload.is_some() || app_run.is_some() {
                let image_path = process["imagePath"]
                    .as_str()
                    .filter(|path| !path.is_empty())
                    .map(str::to_owned);
                // ProcessCatalog identifies each instance as boot:pid:creationFileTime.
                // appRunMembers is a preview, so a partial set cannot authorize
                // ending an entire group or any other process with the same name.
                let identity = |item: &Value| -> Option<(u32, u64)> {
                    let pid = u32::try_from(item["pid"].as_u64()?).ok()?;
                    let mut parts = item["processInstanceId"].as_str()?.rsplitn(3, ':');
                    let created = parts.next()?.parse::<u64>().ok()?;
                    let encoded_pid = parts.next()?.parse::<u32>().ok()?;
                    (pid == encoded_pid && created != 0 && !parts.next()?.is_empty())
                        .then_some((pid, created))
                };
                let instances = if mode == RankingMode::AppRun && members > 1 {
                    let mut group: Vec<_> = process["appRunMembers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(identity)
                        .collect();
                    group.sort_unstable();
                    group.dedup_by_key(|item| item.0);
                    if group.len() as u64 == members
                        && identity(process).is_some_and(|item| group.contains(&item))
                    {
                        group
                    } else {
                        Vec::new()
                    }
                } else {
                    identity(process).into_iter().collect()
                };
                rows.push(ProcessRate {
                    instances,
                    id: if mode == RankingMode::AppRun {
                        process["appRunId"].as_str().unwrap_or(id).to_owned()
                    } else {
                        id.to_owned()
                    },
                    name,
                    pid,
                    image_path,
                    download,
                    upload,
                    app_run,
                    instance_id: id.to_owned(),
                });
            }
        }
    }
    if mode == RankingMode::AppRun {
        let mut grouped: Vec<ProcessRate> = Vec::new();
        let mut positions = std::collections::HashMap::<String, usize>::new();
        for mut row in rows {
            if let Some(&index) = positions.get(&row.id) {
                let existing = &mut grouped[index];
                if row.pid < existing.pid {
                    std::mem::swap(existing, &mut row);
                }
                existing.instances.extend(row.instances);
                existing.download = existing
                    .download
                    .zip(row.download)
                    .map(|(a, b)| a + b)
                    .or(existing.download)
                    .or(row.download);
                existing.upload = existing
                    .upload
                    .zip(row.upload)
                    .map(|(a, b)| a + b)
                    .or(existing.upload)
                    .or(row.upload);
                if let Some(run) = &mut existing.app_run {
                    run.members += row.app_run.as_ref().map_or(1, |run| run.members);
                }
            } else {
                positions.insert(row.id.clone(), grouped.len());
                grouped.push(row);
            }
        }
        for row in &mut grouped {
            row.instances.sort_unstable();
            row.instances.dedup_by_key(|item| item.0);
        }
        // Cumulative totals already cover the entire run on every member.
        grouped.sort_by_key(|row| {
            std::cmp::Reverse(
                row.app_run
                    .as_ref()
                    .map(|run| u128::from(run.received) + u128::from(run.sent)),
            )
        });
        rows = grouped;
    }
    Ok(Snapshot {
        rows,
        quality: quality.to_owned(),
        mode,
    })
}

#[test]
fn full_snapshot_groups_all_members_and_preserves_cumulative_totals() {
    let rows: Vec<_> = (1..=15)
        .map(|pid| {
            json!({
                "pid":pid,"processInstanceId":format!("boot:{pid}:123"),
                "appRunId":"group","rxBytesPerSec":if pid==15 {42} else {0},
                "appRunCoverage":"complete","appRunRxBytes":"100","appRunTxBytes":"50"
            })
        })
        .collect();
    let snapshot = json!({"quality":{"state":"good"},"collecting":true,"processes":rows});
    let rate = parse_snapshot(&snapshot, RankingMode::Rate).unwrap();
    assert_eq!(rate.rows.len(), 15);
    assert_eq!(rate.rows[14].download, Some(42.));
    let app = parse_snapshot(&snapshot, RankingMode::AppRun).unwrap();
    assert_eq!(app.rows.len(), 1);
    let row = &app.rows[0];
    assert_eq!(row.instances.len(), 15);
    assert_eq!(row.download, Some(42.));
    let run = row.app_run.as_ref().unwrap();
    assert_eq!((run.members, run.received, run.sent), (15, 100, 50));
}

#[test]
fn end_targets_require_complete_distinct_process_instances() {
    let mut snapshot = json!({
        "quality":{"state":"complete"},"collecting":true,
        "processes":[{"pid":100,"processInstanceId":"boot:100:1111",
            "rxBytesPerSec":1,"appRunMemberCount":2,
            "appRunMembers":[{"pid":100,"processInstanceId":"boot:100:1111"},
                             {"pid":101,"processInstanceId":"boot:101:2222"}]}]
    });
    let targets = |snapshot: &Value| {
        parse_snapshot(snapshot, RankingMode::AppRun)
            .unwrap()
            .rows
            .remove(0)
            .instances
    };
    assert_eq!(targets(&snapshot), [(100, 1111), (101, 2222)]);
    snapshot["processes"][0]["appRunMemberCount"] = json!(3);
    assert!(targets(&snapshot).is_empty());
    snapshot["processes"][0]["appRunMemberCount"] = json!(2);
    snapshot["processes"][0]["appRunMembers"][1] =
        json!({"pid":100,"processInstanceId":"boot:100:1111"});
    assert!(targets(&snapshot).is_empty());
    snapshot["processes"][0]["appRunMembers"][1] =
        json!({"pid":101,"processInstanceId":"boot:102:2222"});
    assert!(targets(&snapshot).is_empty());
    let rate = parse_snapshot(&snapshot, RankingMode::Rate).unwrap();
    assert_eq!(rate.rows[0].instances, [(100, 1111)]);
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum ApplicationSort {
    #[default]
    Total,
    Download,
    Upload,
    Name,
}

#[derive(Clone)]
pub struct HistoryQuery {
    pub from: chrono::DateTime<chrono::Utc>,
    pub to: chrono::DateTime<chrono::Utc>,
    pub resolution: u32,
    pub instance: Option<String>,
    pub by_application: bool,
    pub application_keyword: String,
    pub application_sort: ApplicationSort,
}

pub struct HistoryRow {
    pub timestamp: Option<String>,
    pub name: String,
    pub image_path: Option<String>,
    pub received: u64,
    pub sent: u64,
}

pub struct HistoryPage {
    pub rows: Vec<HistoryRow>,
    pub coverage: String,
    pub next: Option<String>,
    pub totals: Option<(u64, u64)>,
}

pub fn clear_history() -> io::Result<()> {
    let mut pipe = connect()?;
    let response = request(&mut pipe, "clearHistory", json!({ "confirm": true }))?;
    if response["scope"].as_str() == Some("own") && response["cleared"].as_bool() == Some(true) {
        Ok(())
    } else {
        Err(invalid(
            "The traffic service did not confirm that history was cleared",
        ))
    }
}

pub fn history(query: &HistoryQuery, cursor: Option<&str>) -> io::Result<HistoryPage> {
    let mut pipe = connect()?;
    let mut options = json!({
        "from": query.from.to_rfc3339(), "to": query.to.to_rfc3339(),
        "resolutionSec": query.resolution, "limit": 40
    });
    if let Some(instance) = &query.instance {
        options["processInstanceId"] = instance.clone().into();
    } else if query.by_application {
        options["groupBy"] = "application".into();
        if !query.application_keyword.is_empty() {
            options["applicationKeyword"] = query.application_keyword.clone().into();
        }
        match query.application_sort {
            ApplicationSort::Total => {}
            ApplicationSort::Download => options["applicationSort"] = "download".into(),
            ApplicationSort::Upload => options["applicationSort"] = "upload".into(),
            ApplicationSort::Name => options["applicationSort"] = "name".into(),
        }
    }
    if let Some(cursor) = cursor {
        options["cursor"] = cursor.into();
    }
    let page = request(&mut pipe, "history", options)?;
    let rows = page["rows"]
        .as_array()
        .ok_or_else(|| invalid("History page is missing rows"))?;
    let grouped = page["groupBy"].as_str() == Some("application");
    if grouped != query.by_application {
        return Err(invalid("Unexpected traffic history grouping"));
    }
    if grouped
        && (!query.application_keyword.is_empty()
            || query.application_sort != ApplicationSort::Total)
        && page["applicationOptions"].as_bool() != Some(true)
    {
        return Err(invalid(
            "The traffic service does not support application filters and sorting",
        ));
    }
    let rows = rows
        .iter()
        .map(|row| {
            if let Some(instance) = &query.instance
                && row["processInstanceId"].as_str() != Some(instance)
            {
                return Err(invalid("Unexpected process instance in history response"));
            }
            let timestamp = if grouped {
                None
            } else {
                let raw = row["bucketStart"]
                    .as_str()
                    .ok_or_else(|| invalid("History row has no bucket time"))?;
                let time = chrono::DateTime::parse_from_rfc3339(raw).map_err(io::Error::other)?;
                Some(
                    time.with_timezone(&chrono::Local)
                        .format("%m-%d %H:%M")
                        .to_string(),
                )
            };
            let name = row["name"]
                .as_str()
                .ok_or_else(|| invalid("History row has no name"))?;
            let image_path = row["imagePath"]
                .as_str()
                .filter(|path| !path.is_empty())
                .map(str::to_owned);
            Ok(HistoryRow {
                timestamp,
                name: name.to_owned(),
                image_path,
                received: stored_bytes(row, "rxBytes")?,
                sent: stored_bytes(row, "txBytes")?,
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    let coverage = page["coverageSummary"]["state"]
        .as_str()
        .ok_or_else(|| invalid("History page is missing coverage"))?
        .to_owned();
    let totals = page
        .get("recordedTotals")
        .map(|value| {
            Ok::<_, io::Error>((
                stored_bytes(value, "rxBytes")?,
                stored_bytes(value, "txBytes")?,
            ))
        })
        .transpose()?;
    Ok(HistoryPage {
        rows,
        coverage,
        totals,
        next: page["nextCursor"].as_str().map(str::to_owned),
    })
}

fn stored_bytes(value: &Value, name: &str) -> io::Result<u64> {
    value[name]
        .as_str()
        .and_then(|bytes| bytes.parse().ok())
        .ok_or_else(|| invalid("Invalid traffic history byte total"))
}

fn connect() -> io::Result<File> {
    let manager = Service(unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) });
    if manager.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    let service = Service(unsafe {
        OpenServiceW(
            manager.0,
            SERVICE,
            SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG,
        )
    });
    if service.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    let pid = service.pid()?;
    service.verify_configuration()?;
    let wide: Vec<_> = PIPE.encode_utf16().chain([0]).collect();
    let start = Instant::now();
    let pipe = loop {
        let remaining = CONNECT_MS.saturating_sub(start.elapsed().as_millis() as u32);
        if remaining == 0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Traffic pipe remained busy",
            ));
        }
        if unsafe { WaitNamedPipeW(wide.as_ptr(), remaining) } == 0 {
            return Err(io::Error::last_os_error());
        }
        match OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
            .open(PIPE)
        {
            Ok(pipe) => break pipe,
            // Another client can claim the pipe after WaitNamedPipeW succeeds.
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {}
            Err(error) => return Err(error),
        }
    };
    let mut server = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle() as HANDLE, &mut server) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if server != pid || server != service.pid()? {
        return Err(invalid(
            "Traffic pipe does not belong to the running service",
        ));
    }
    Ok(pipe)
}

struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseServiceHandle(self.0) };
        }
    }
}

impl Service {
    fn pid(&self) -> io::Result<u32> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut length = 0;
        if unsafe {
            QueryServiceStatusEx(
                self.0,
                SC_STATUS_PROCESS_INFO,
                (&mut status as *mut SERVICE_STATUS_PROCESS).cast(),
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut length,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if status.dwServiceType != SERVICE_WIN32_OWN_PROCESS
            || status.dwCurrentState != SERVICE_RUNNING
            || status.dwProcessId == 0
        {
            return Err(invalid(
                "PaneTraffic is not running as its own service process",
            ));
        }
        Ok(status.dwProcessId)
    }

    fn verify_configuration(&self) -> io::Result<()> {
        verify_acl(
            w!(r"MACHINE\SYSTEM\CurrentControlSet\Services\PaneTraffic"),
            SE_REGISTRY_KEY,
        )?;
        let mut length = 0;
        unsafe { QueryServiceConfigW(self.0, null_mut(), 0, &mut length) };
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
            return Err(error);
        }
        let mut buffer = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        let config = buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        if unsafe { QueryServiceConfigW(self.0, config, length, &mut length) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let account = unsafe { read_wide((*config).lpServiceStartName) };
        let image = unsafe { read_wide((*config).lpBinaryPathName) };
        let image = image.to_string_lossy();
        let path = image
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .filter(|path| !path.contains('"'))
            .map(PathBuf::from)
            .ok_or_else(|| invalid("Unexpected PaneTraffic executable configuration"))?;
        if !account.eq_ignore_ascii_case("LocalSystem")
            || !path.is_absolute()
            || !path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("Pane.TrafficService.exe"))
        {
            return Err(invalid("Unexpected PaneTraffic executable configuration"));
        }
        let program_data = program_data()?;
        let root = program_data.join("Pane").join("traffic").join("service");
        let matches_root = |path: &Path, root: &Path| {
            let path = path.to_string_lossy().to_lowercase();
            let root = root.to_string_lossy().to_lowercase();
            path.strip_prefix(&root)
                .is_some_and(|relative| relative.starts_with('\\'))
        };
        let canonical = path.canonicalize()?;
        if !matches_root(&path, &root)
            || !matches_root(&canonical, &root.canonicalize()?)
            || canonical
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_lowercase()
                != path.to_string_lossy().to_lowercase()
        {
            return Err(invalid(
                "PaneTraffic must run from the protected ProgramData service directory",
            ));
        }
        for component in path.ancestors().take_while(|path| {
            !path
                .as_os_str()
                .eq_ignore_ascii_case(program_data.as_os_str())
        }) {
            if component.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(invalid(
                    "Unexpected reparse point in the traffic service path",
                ));
            }
            let wide: Vec<_> = component.as_os_str().encode_wide().chain([0]).collect();
            verify_acl(wide.as_ptr(), SE_FILE_OBJECT)?;
        }
        Ok(())
    }
}

unsafe fn read_wide(pointer: *const u16) -> OsString {
    if pointer.is_null() {
        return OsString::new();
    }
    unsafe {
        let length = (0..).take_while(|&i| *pointer.add(i) != 0).count();
        OsString::from_wide(std::slice::from_raw_parts(pointer, length))
    }
}

fn program_data() -> io::Result<PathBuf> {
    let mut pointer = null_mut();
    let result =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramData, 0, null_mut(), &mut pointer) };
    if result < 0 {
        return Err(io::Error::other(format!(
            "ProgramData lookup failed with HRESULT 0x{:08X}",
            result as u32
        )));
    }
    let value = unsafe { read_wide(pointer) };
    unsafe { CoTaskMemFree(pointer.cast()) };
    Ok(PathBuf::from(value))
}

fn verify_acl(name: *const u16, kind: SE_OBJECT_TYPE) -> io::Result<()> {
    unsafe {
        let (mut owner, mut acl, mut descriptor) = (null_mut(), null_mut(), null_mut());
        let code = GetNamedSecurityInfoW(
            name,
            kind,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        );
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        let result = verify_rules(owner, acl, kind);
        LocalFree(descriptor);
        result
    }
}

unsafe fn trusted(sid: PSID) -> bool {
    !sid.is_null()
        && unsafe {
            IsWellKnownSid(sid, WinLocalSystemSid) != 0
                || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
        }
}

unsafe fn verify_rules(owner: PSID, acl: *mut ACL, kind: SE_OBJECT_TYPE) -> io::Result<()> {
    unsafe {
        if !trusted(owner) || acl.is_null() {
            return Err(invalid("Unexpected traffic service owner or permissions"));
        }
        for index in 0..(*acl).AceCount {
            let mut rule = null_mut();
            if GetAce(acl, u32::from(index), &mut rule) == 0 {
                return Err(io::Error::last_os_error());
            }
            let header = &*rule.cast::<ACE_HEADER>();
            match header.AceType {
                0 => {}        // ACCESS_ALLOWED_ACE_TYPE
                1 => continue, // ACCESS_DENIED_ACE_TYPE
                _ => {
                    return Err(invalid(
                        "Unsupported access rule on traffic service configuration",
                    ));
                }
            }
            let rule = &*rule.cast::<ACCESS_ALLOWED_ACE>();
            let sid = (&raw const rule.SidStart).cast_mut().cast();
            if trusted(sid) {
                continue;
            }
            if kind == SE_FILE_OBJECT {
                if rule.Mask & !(FILE_GENERIC_READ | FILE_GENERIC_EXECUTE) != 0 {
                    return Err(invalid(
                        "Traffic service files are writable by an untrusted principal",
                    ));
                }
            } else {
                // These are Windows registry KEY_SET_VALUE, KEY_CREATE_SUB_KEY,
                // DELETE, WRITE_DAC, WRITE_OWNER, GENERIC_WRITE and GENERIC_ALL.
                const WRITE: u32 = 0x500d0006;
                if (u32::from(header.AceFlags) & INHERIT_ONLY_ACE) != 0 || rule.Mask & WRITE == 0 {
                    continue;
                }
                let mut text = null_mut();
                if ConvertSidToStringSidW(sid, &mut text) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let value = read_wide(text);
                LocalFree(text.cast());
                let value = value.to_string_lossy();
                if !value.starts_with("S-1-5-80-") || value.split('-').count() != 9 {
                    return Err(invalid(
                        "Traffic service registry settings are writable by an untrusted principal",
                    ));
                }
            }
        }
        Ok(())
    }
}

fn request(pipe: &mut File, operation: &str, mut fields: Value) -> io::Result<Value> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let id = format!("pane-{}-{next}", std::process::id());
    fields["v"] = 1.into();
    fields["id"] = id.clone().into();
    fields["op"] = operation.into();
    fields["scope"] = "own".into();
    let mut frame = serde_json::to_vec(&fields)?;
    frame.push(b'\n');
    pipe.write_all(&frame)?;
    let start = Instant::now();
    let mut response = Vec::new();
    while start.elapsed() < RESPONSE_BUDGET {
        let mut available = 0;
        if unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle() as HANDLE,
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if available == 0 {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        let end = response.len() + available as usize;
        if end > RESPONSE_LIMIT {
            return Err(invalid("Traffic service response exceeds the frame size"));
        }
        let start = response.len();
        response.resize(end, 0);
        pipe.read_exact(&mut response[start..])?;
        if response.last() == Some(&b'\n') {
            let frame: Value = serde_json::from_slice(&response)?;
            if frame.get("v").and_then(Value::as_u64) != Some(1)
                || frame.get("id").and_then(Value::as_str) != Some(id.as_str())
            {
                return Err(invalid("Unexpected traffic service response"));
            }
            if frame.get("ok").and_then(Value::as_bool) != Some(true) {
                return Err(io::Error::other(format!(
                    "Traffic service rejected the request ({})",
                    frame["error"]
                )));
            }
            return frame
                .get("data")
                .cloned()
                .ok_or_else(|| invalid("Traffic service response has no data"));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "Traffic service did not respond",
    ))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
#[test]
#[ignore = "requires a running PaneTraffic service and an own access grant"]
fn installed_service_own_status() {
    let enabled = status().expect("trusted PaneTraffic own status");
    println!("PaneTraffic own collection enabled: {enabled}");
}

#[cfg(test)]
#[test]
#[ignore = "requires running PaneTraffic with own process collection already enabled"]
fn installed_service_own_lease() {
    let mut pipe = connect().unwrap();
    assert_eq!(
        request(&mut pipe, "status", json!({})).unwrap()["enabled"],
        true
    );
    let lease = request(&mut pipe, "lease.acquire", json!({})).unwrap();
    let identity = json!({
        "generation": lease["generation"], "collectorEpoch": lease["collectorEpoch"]
    });
    let check = (|| -> io::Result<()> {
        request(&mut pipe, "lease.renew", identity.clone())?;
        // The interval in which the lease starts has incomplete coverage.
        // Observe it and the following full interval separately.
        std::thread::sleep(crate::traffic::INTERVAL);
        let initial = read_snapshot(&mut pipe)?;
        println!("Initial sampling quality: {}", initial["quality"]["state"]);
        std::thread::sleep(crate::traffic::INTERVAL);
        let full = read_snapshot(&mut pipe)?;
        assert!(full["nextCursor"].is_null());
        for mode in [RankingMode::Rate, RankingMode::AppRun] {
            let parsed = parse_snapshot(&full, mode)?;
            println!(
                "Full {} snapshot: {} rows, quality {}, reason {}",
                mode.query(),
                parsed.rows.len(),
                parsed.quality,
                full["quality"]["reason"]
            );
            let frame = request(
                &mut pipe,
                "snapshot.ranking",
                json!({ "paginate": false, "limit": 12, "rankingMode": mode.query() }),
            )?;
            let sample = parse_snapshot(&frame, mode)?;
            println!(
                "PaneTraffic {} collector quality: {}",
                mode.query(),
                sample.quality
            );
        }
        Ok(())
    })();
    request(&mut pipe, "lease.release", identity).unwrap();
    assert_eq!(
        request(&mut pipe, "status", json!({})).unwrap()["hasLease"],
        false
    );
    check.unwrap();
}

#[cfg(test)]
#[test]
#[ignore = "requires a running PaneTraffic service and an own access grant"]
fn installed_service_own_history() {
    let to = chrono::Utc::now();
    let from =
        chrono::DateTime::from_timestamp((to.timestamp() - 3600).div_euclid(60) * 60, 0).unwrap();
    let query = HistoryQuery {
        from,
        to,
        resolution: 60,
        instance: None,
        by_application: true,
        application_keyword: String::new(),
        application_sort: ApplicationSort::Total,
    };
    let result = history(&query, None).unwrap();
    println!(
        "History coverage: {}. Rows: {}",
        result.coverage,
        result.rows.len()
    );
}
