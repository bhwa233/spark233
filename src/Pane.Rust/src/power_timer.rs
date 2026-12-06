use crate::i18n::{self, ResolvedLanguage, tr};
use chrono::{DateTime, Duration, Local, TimeZone};
use regex::Regex;
use std::sync::LazyLock;

// Follow Pane's existing scheduling window and one-minute reminder.
pub const REMINDER: Duration = Duration::minutes(1);
pub const MAXIMUM: Duration = Duration::hours(24);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum PowerAction {
    #[default]
    Shutdown,
    Restart,
    Sleep,
}

impl PowerAction {
    pub fn name(self) -> &'static str {
        match self {
            Self::Shutdown => tr("关机", "關機", "Shut down"),
            Self::Restart => tr("重启", "重新啟動", "Restart"),
            Self::Sleep => tr("睡眠", "睡眠", "Sleep"),
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "关机" | "關機" | "gj" | "shutdown" => Some(Self::Shutdown),
            "重启" | "重啟" | "重新啟動" | "cq" | "restart" => Some(Self::Restart),
            "睡眠" | "sm" | "sleep" => Some(Self::Sleep),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule {
    pub action: PowerAction,
    pub at: DateTime<Local>,
}

#[derive(Clone, Copy)]
pub enum LauncherAction {
    Open,
    Cancel,
    Schedule(Schedule),
}

impl LauncherAction {
    pub fn name(self) -> String {
        match self {
            Self::Open => tr("定时关机", "定時關機", "Power timer").to_owned(),
            Self::Cancel => tr("取消定时", "取消定時", "Cancel power timer").to_owned(),
            Self::Schedule(schedule) => schedule.label(),
        }
    }
}

pub fn launcher_action(query: &str, now: DateTime<Local>) -> Option<LauncherAction> {
    let query = query.trim().to_ascii_lowercase();
    if [
        "取消定时",
        "取消定時",
        "取消关机",
        "取消關機",
        "qxds",
        "cancel timer",
    ]
    .contains(&query.as_str())
    {
        return Some(LauncherAction::Cancel);
    }
    if PowerAction::parse(&query).is_some()
        || [
            "定时关机",
            "定時關機",
            "定时",
            "定時",
            "dsgj",
            "ds",
            "power timer",
        ]
        .contains(&query.as_str())
    {
        return Some(LauncherAction::Open);
    }
    parse(&query, now).map(LauncherAction::Schedule)
}

fn parse(text: &str, now: DateTime<Local>) -> Option<Schedule> {
    const ACTION: &str =
        r"(?P<action>关机|關機|重启|重啟|重新啟動|睡眠|gj|cq|sm|shutdown|restart|sleep)";
    const MINUTES: &str = r"(?P<number>[0-9]+(?:\.[0-9]+)?|十[一二]|[一两兩二三四五六七八九十半])";
    const UNIT: &str = r"(?P<unit>分钟|分鐘|分|min|m|个小时|個小時|小时|小時|h)";
    const CLOCK: &str =
        r"(?P<hour>[0-9]{1,2})(?::(?P<minute>[0-9]{2})|[点點](?P<point>半|[0-9]{1,2})?分?)";
    static PATTERNS: LazyLock<[Regex; 4]> = LazyLock::new(|| {
        [
            format!(r"^{MINUTES}\s*{UNIT}\s*[后後]?\s*{ACTION}$"),
            format!(r"^(?P<part>上午|下午|晚上)?\s*{CLOCK}\s*{ACTION}$"),
            format!(r"^{ACTION}\s*{MINUTES}\s*{UNIT}?$"),
            format!(r"^{ACTION}\s*{CLOCK}$"),
        ]
        .map(|pattern| Regex::new(&pattern).expect("power timer pattern"))
    });
    let text = text.trim().to_ascii_lowercase().replace('：', ":");
    let captures = PATTERNS
        .iter()
        .find_map(|pattern| pattern.captures(&text))?;
    let get = |name| captures.name(name).map(|matched| matched.as_str());
    let action = PowerAction::parse(get("action")?)?;
    let at = if let Some(number) = get("number") {
        let number = match number {
            "一" => 1.,
            "两" | "兩" | "二" => 2.,
            "三" => 3.,
            "四" => 4.,
            "五" => 5.,
            "六" => 6.,
            "七" => 7.,
            "八" => 8.,
            "九" => 9.,
            "十" => 10.,
            "十一" => 11.,
            "十二" => 12.,
            "半" => 0.5,
            other => other.parse::<f64>().ok()?,
        };
        let minutes = if matches!(
            get("unit"),
            Some("个小时" | "個小時" | "小时" | "小時" | "h")
        ) {
            number * 60.
        } else {
            number
        };
        if !(1.0..=1440.0).contains(&minutes) {
            return None;
        }
        now + Duration::milliseconds((minutes * 60_000.).round() as i64)
    } else {
        let mut hour = get("hour")?.parse::<u32>().ok()?;
        let minute = match get("minute").or_else(|| get("point")) {
            Some("半") => 30,
            Some(minute) => minute.parse().ok()?,
            None => 0,
        };
        if matches!(get("part"), Some("下午" | "晚上")) && hour < 12 {
            hour += 12;
        }
        let mut date = now.date_naive();
        if date.and_hms_opt(hour, minute, 0)? <= now.naive_local() {
            date = date.succ_opt()?;
        }
        Local
            .from_local_datetime(&date.and_hms_opt(hour, minute, 0)?)
            .earliest()?
    };
    let delay = at - now;
    (REMINDER..=MAXIMUM)
        .contains(&delay)
        .then_some(Schedule { action, at })
}

pub enum ClockChange {
    Missed,
    Recalculate(Schedule),
}

impl Schedule {
    pub fn label(self) -> String {
        let action = self.action.name();
        let days = (self.at.date_naive() - Local::now().date_naive()).num_days();
        let time = self.at.format("%H:%M");
        match (i18n::current(), days) {
            (ResolvedLanguage::En, 0) => format!("{action} at {time}"),
            (ResolvedLanguage::En, 1) => format!("{action} tomorrow at {time}"),
            (ResolvedLanguage::En, _) => {
                format!("{action} at {}", self.at.format("%Y-%m-%d %H:%M"))
            }
            (_, 0) => format!("{time} {action}"),
            (_, 1) => format!("明天 {time} {action}"),
            (_, _) => format!("{} {action}", self.at.format("%Y-%m-%d %H:%M")),
        }
    }

    pub fn clock_changed(self, now: DateTime<Local>) -> ClockChange {
        let left = self.at - now;
        if left < -REMINDER {
            ClockChange::Missed
        } else {
            ClockChange::Recalculate(Self {
                at: self.at.max(now + REMINDER),
                ..self
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_and_absolute_requests_resolve_in_local_time() {
        let now = Local
            .with_ymd_and_hms(2026, 12, 2, 23, 0, 0)
            .single()
            .unwrap();
        assert_eq!(
            parse("半小时后关机", now),
            Some(Schedule {
                action: PowerAction::Shutdown,
                at: now + Duration::minutes(30),
            })
        );
        assert_eq!(
            parse("00：30 睡眠", now),
            Some(Schedule {
                action: PowerAction::Sleep,
                at: now + Duration::minutes(90),
            })
        );
        assert!(parse("restart 0.5 min", now).is_none());
        assert!(parse("shutdown 25h", now).is_none());
    }

    #[test]
    fn time_change_rearms_near_deadline_and_marks_old_deadline_missed() {
        let at = Local
            .with_ymd_and_hms(2026, 12, 2, 23, 0, 0)
            .single()
            .unwrap();
        let schedule = Schedule {
            action: PowerAction::Restart,
            at,
        };
        let near = at + Duration::seconds(10);
        assert!(matches!(schedule.clock_changed(near),
            ClockChange::Recalculate(new) if new.at == near + REMINDER));
        assert!(matches!(
            schedule.clock_changed(at + Duration::seconds(61)),
            ClockChange::Missed
        ));
    }
}
