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
