use std::{
    collections::{BTreeMap, VecDeque},
    io, ptr,
    time::{Duration, Instant},
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, MIB_IF_ROW2,
    MIB_IF_TABLE2,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;

// Match the existing one-second sampler and 60-second trend. A gap over five
// seconds starts a new baseline so suspend/resume does not smear the rates.
pub const INTERVAL: Duration = Duration::from_secs(1);
const TREND_WINDOW: Duration = Duration::from_secs(60);
const BASELINE_GAP: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub struct Rate {
    pub download: f64,
    pub upload: f64,
}

pub struct Adapter {
    pub name: String,
    received: u64,
    sent: u64,
}

pub type Counters = BTreeMap<(u64, u32), Adapter>;

pub fn physical_adapters() -> io::Result<Counters> {
    let mut table = ptr::null_mut::<MIB_IF_TABLE2>();
    let status = unsafe { GetIfTable2(&mut table) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    unsafe {
        let count = (*table).NumEntries as usize;
        let rows =
            std::slice::from_raw_parts(ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>(), count);
        let mut adapters = BTreeMap::new();
        for row in rows {
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            // MIB_IF_ROW2's first two flags are HardwareInterface and FilterInterface.
            if flags & 0b11 != 0b01
                || row.OperStatus != IfOperStatusUp
                || matches!(row.Type, IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL)
            {
                continue;
            }
            let end = row
                .Alias
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(row.Alias.len());
            adapters.insert(
                (row.InterfaceLuid.Value, row.InterfaceIndex),
                Adapter {
                    name: String::from_utf16_lossy(&row.Alias[..end]),
                    received: row.InOctets,
                    sent: row.OutOctets,
                },
            );
        }
        FreeMibTable(table.cast());
        Ok(adapters)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_counter_table_can_be_read() {
        let adapters = physical_adapters().unwrap();
        assert!(adapters.values().all(|adapter| !adapter.name.is_empty()));
    }

    #[test]
    fn reset_discards_old_baseline_and_trend() {
        let mut sampler = Sampler::default();
        let start = Instant::now();
        let snapshot = |received, sent| {
            Ok(BTreeMap::from([(
                (1, 2),
                Adapter {
                    name: "Adapter".to_owned(),
                    received,
                    sent,
                },
            )]))
        };
        sampler.update(snapshot(100, 200), start);
        sampler.update(snapshot(160, 240), start + Duration::from_secs(2));
        let rate = sampler.rate.unwrap();
        assert_eq!((rate.download, rate.upload), (30., 20.));
        sampler.update(snapshot(10, 20), start + Duration::from_secs(3));
        assert!(sampler.rate.is_none() && sampler.trend.is_empty());
        sampler.update(snapshot(17, 23), start + Duration::from_secs(4));
        let rate = sampler.rate.unwrap();
        assert_eq!((rate.download, rate.upload), (7., 3.));
    }
}

#[derive(Default)]
pub struct Sampler {
    previous: Option<(Instant, Counters)>,
    pub trend: VecDeque<(Instant, Rate)>,
    pub adapters: Vec<String>,
    pub rate: Option<Rate>,
    pub error: Option<String>,
}

impl Sampler {
    pub fn update(&mut self, counters: io::Result<Counters>, at: Instant) {
        match counters {
            Ok(counters) => {
                self.adapters = counters
                    .values()
                    .map(|adapter| adapter.name.clone())
                    .collect();
                self.rate = self.previous.as_ref().and_then(|(last, previous)| {
                    let gap = at.checked_duration_since(*last)?;
                    if gap.is_zero()
                        || gap > BASELINE_GAP
                        || counters.is_empty()
                        || previous.len() != counters.len()
                    {
                        return None;
                    }
                    let mut rate = Rate {
                        download: 0.,
                        upload: 0.,
                    };
                    for (identity, row) in &counters {
                        let baseline = previous.get(identity)?;
                        rate.download +=
                            row.received.checked_sub(baseline.received)? as f64 / gap.as_secs_f64();
                        rate.upload +=
                            row.sent.checked_sub(baseline.sent)? as f64 / gap.as_secs_f64();
                    }
                    Some(rate)
                });
                self.previous = Some((at, counters));
                self.error = None;
            }
            Err(error) => {
                self.previous = None;
                self.adapters.clear();
                self.rate = None;
                self.error = Some(error.to_string());
            }
        }
        if let Some(rate) = self.rate {
            while self
                .trend
                .front()
                .is_some_and(|(point, _)| at.duration_since(*point) > TREND_WINDOW)
            {
                self.trend.pop_front();
            }
            self.trend.push_back((at, rate));
        } else {
            self.trend.clear();
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct ResourceUsage {
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    pub memory: Option<f64>,
    pub disk: Option<f64>,
}

pub struct ResourceUsageSampler {
    query: usize,
    cpu: usize,
    gpu: usize,
    disk: usize,
}

unsafe impl Send for ResourceUsageSampler {}

impl Default for ResourceUsageSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceUsageSampler {
    const MORE_DATA: u32 = 0x8000_07D2;
    const DOUBLE_FORMAT: u32 = 0x0200;
    const NO_CAP: u32 = 0x8000;

    pub fn new() -> Self {
        let mut query = 0usize;
        if unsafe { PdhOpenQueryW(ptr::null(), 0, &mut query) } != 0 {
            return Self {
                query: 0,
                cpu: 0,
                gpu: 0,
                disk: 0,
            };
        }
        let add = |path: &str| {
            let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
            let mut counter = 0usize;
            if unsafe { PdhAddEnglishCounterW(query, wide.as_ptr(), 0, &mut counter) } == 0 {
                counter
            } else {
                0
            }
        };
        Self {
            query,
            cpu: add(r"\Processor Information(_Total)\% Processor Time"),
            gpu: add(r"\GPU Engine(*)\Utilization Percentage"),
            disk: add(r"\PhysicalDisk(*)\% Idle Time"),
        }
    }

    pub fn sample(&self) -> ResourceUsage {
        let mut mem = MemoryStatusEx {
            length: size_of::<MemoryStatusEx>() as u32,
            ..Default::default()
        };
        let memory =
            (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0).then_some(mem.memory_load as f64);
        if self.query == 0 || unsafe { PdhCollectQueryData(self.query) } != 0 {
            return ResourceUsage {
                cpu: None,
                gpu: None,
                memory,
                disk: None,
            };
        }
        let mut value = PdhFmtCounterValue::default();
        let cpu = (self.cpu != 0
            && unsafe {
                PdhGetFormattedCounterValue(
                    self.cpu,
                    Self::DOUBLE_FORMAT,
                    ptr::null_mut(),
                    &mut value,
                )
            } == 0
            && value.valid())
        .then_some(value.number);

        let mut engines = std::collections::HashMap::<String, f64>::new();
        for (name, utilization) in Self::read_array(self.gpu) {
            if let Some(pos) = name.find("_luid_") {
                *engines.entry(name[pos..].to_owned()).or_insert(0.) += utilization;
            }
        }
        let gpu = engines.into_values().reduce(f64::max);

        let mut disk: Option<f64> = None;
        for (name, idle) in Self::read_array(self.disk) {
            if name.eq_ignore_ascii_case("_Total") {
                continue;
            }
            let busy = (100. - idle).max(0.);
            disk = Some(disk.map_or(busy, |cur| cur.max(busy)));
        }

        ResourceUsage {
            cpu,
            gpu,
            memory,
            disk,
        }
    }

    fn read_array(counter: usize) -> Vec<(String, f64)> {
        let mut out = Vec::new();
        if counter == 0 {
            return out;
        }
        let mut size = 0u32;
        let mut count = 0u32;
        let flags = Self::DOUBLE_FORMAT | Self::NO_CAP;
        if unsafe {
            PdhGetFormattedCounterArrayW(counter, flags, &mut size, &mut count, ptr::null_mut())
        } != Self::MORE_DATA
            || size == 0
        {
            return out;
        }
        let item_size = size_of::<PdhFmtCounterValueItemW>();
        let mut buffer = vec![0u8; size as usize];
        if unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                flags,
                &mut size,
                &mut count,
                buffer.as_mut_ptr().cast(),
            )
        } != 0
        {
            return out;
        }
        let items = count as usize;
        if items * item_size > buffer.len() {
            return out;
        }
        for i in 0..items {
            let item = unsafe {
                ptr::read_unaligned(
                    buffer
                        .as_ptr()
                        .add(i * item_size)
                        .cast::<PdhFmtCounterValueItemW>(),
                )
            };
            if item.value.valid() && !item.name.is_null() {
                let mut len = 0usize;
                while unsafe { *item.name.add(len) } != 0 {
                    len += 1;
                }
                let slice = unsafe { std::slice::from_raw_parts(item.name, len) };
                out.push((String::from_utf16_lossy(slice), item.value.number));
            }
        }
        out
    }
}

impl Drop for ResourceUsageSampler {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe { PdhCloseQuery(self.query) };
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct MemoryStatusEx {
    length: u32,
    memory_load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page_file: u64,
    avail_page_file: u64,
    total_virtual: u64,
    avail_virtual: u64,
    avail_extended_virtual: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PdhFmtCounterValue {
    status: u32,
    _pad: u32,
    number: f64,
}

impl PdhFmtCounterValue {
    fn valid(self) -> bool {
        matches!(self.status, 0 | 1) && self.number.is_finite()
    }
}

#[repr(C)]
struct PdhFmtCounterValueItemW {
    name: *const u16,
    value: PdhFmtCounterValue,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
}

#[link(name = "pdh")]
unsafe extern "system" {
    fn PdhOpenQueryW(source: *const u16, user_data: usize, query: *mut usize) -> u32;
    fn PdhAddEnglishCounterW(
        query: usize,
        path: *const u16,
        user_data: usize,
        counter: *mut usize,
    ) -> u32;
    fn PdhCollectQueryData(query: usize) -> u32;
    fn PdhGetFormattedCounterValue(
        counter: usize,
        format: u32,
        counter_type: *mut u32,
        value: *mut PdhFmtCounterValue,
    ) -> u32;
    fn PdhGetFormattedCounterArrayW(
        counter: usize,
        format: u32,
        buffer_size: *mut u32,
        item_count: *mut u32,
        item_buffer: *mut PdhFmtCounterValueItemW,
    ) -> u32;
    fn PdhCloseQuery(query: usize) -> u32;
}
