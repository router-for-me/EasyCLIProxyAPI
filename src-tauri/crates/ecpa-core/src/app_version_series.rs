//! Application update identity, independent of the package's runtime version.
use chrono::{DateTime, NaiveDate, Utc};
use semver::Version;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AppVersionSeries { Stable, Preview }

impl AppVersionSeries {
    pub fn for_channel(channel: &str) -> Self {
        if channel == "preview" || channel.starts_with("preview-") { Self::Preview } else { Self::Stable }
    }

    pub fn accepts(self, version: &str) -> bool {
        match self {
            Self::Stable => stable_version(version).is_some(),
            Self::Preview => preview_coordinate(version).is_some(),
        }
    }

    pub fn newer(self, current: &str, candidate: &str) -> bool {
        match self {
            Self::Stable => stable_version(current).zip(stable_version(candidate)).is_some_and(|(cur, cand)| cand.cmp_precedence(&cur).is_gt()),
            Self::Preview => preview_coordinate(current).zip(preview_coordinate(candidate)).is_some_and(|(cur, cand)| cand > cur),
        }
    }
}

fn parse_version(version: &str) -> Option<Version> { Version::parse(version.trim().trim_start_matches('v')).ok() }
fn stable_version(version: &str) -> Option<Version> { parse_version(version).filter(|v| v.pre.is_empty()) }
fn format_preview_stamp(stamp: DateTime<Utc>) -> String { stamp.format("%Y%m%d-%H%M").to_string() }

pub fn preview_stamp(stamp: &str) -> Option<DateTime<Utc>> {
    let (date, time) = stamp.split_once('-')?;
    if date.len() != 8 || time.len() != 4 || !date.bytes().chain(time.bytes()).all(|b| b.is_ascii_digit()) { return None; }
    let date = NaiveDate::parse_from_str(date, "%Y%m%d").ok()?;
    Some(date.and_hms_opt(time[..2].parse().ok()?, time[2..].parse().ok()?, 0)?.and_utc())
}

pub fn is_preview_package(version: &str) -> bool {
    parse_version(version).is_some_and(|v| v.pre.as_str() == "preview" || v.pre.as_str().starts_with("preview."))
}

pub fn preview_version_stamp(version: &str) -> Option<DateTime<Utc>> {
    preview_stamp(parse_version(version)?.pre.as_str().strip_prefix("preview.")?)
}

fn preview_coordinate(value: &str) -> Option<DateTime<Utc>> {
    preview_stamp(value).or_else(|| preview_version_stamp(value))
}

pub fn preview_display_coordinate(version: &str) -> Option<String> {
    preview_coordinate(version).map(format_preview_stamp)
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppVersionBaselines {
    pub installed_series: Option<AppVersionSeries>,
    pub stable: Option<String>,
    pub preview: Option<String>,
}

impl AppVersionBaselines {
    pub fn from_local(
        release_family: Option<&str>, stable: Option<&str>, preview: Option<&str>,
        package_version: &str, legacy_portable_version: Option<&str>,
    ) -> Self {
        let stable_id = |v: &str| stable_version(v).map(|_| super::normalize_version(v));
        if let Some(family) = release_family {
            let (stable, preview) = (stable.and_then(stable_id), preview.and_then(preview_display_coordinate));
            let installed_series = match family {
                "stable" if stable.is_some() && stable == stable_id(package_version) => Some(AppVersionSeries::Stable),
                "preview" if preview.is_some() && preview == preview_display_coordinate(package_version) && is_preview_package(package_version) => Some(AppVersionSeries::Preview),
                _ => None,
            };
            return Self { stable, preview, installed_series };
        }
        let stable = legacy_portable_version
            .filter(|v| parse_version(v).zip(parse_version(package_version)).is_some_and(|(a, b)| a == b))
            .and_then(stable_id);
        let preview = preview_version_stamp(package_version).map(format_preview_stamp);
        let installed_series = if stable.is_some() { Some(AppVersionSeries::Stable) }
            else if is_preview_package(package_version) { Some(AppVersionSeries::Preview) }
            else { None };
        Self { stable, preview, installed_series }
    }

    pub fn installed_baseline(&self, series: AppVersionSeries) -> Option<&str> {
        self.installed_series.filter(|f| *f == series).and_then(|_| self.get(series))
    }

    pub fn get(&self, series: AppVersionSeries) -> Option<&str> {
        match series { AppVersionSeries::Stable => self.stable.as_deref(), AppVersionSeries::Preview => self.preview.as_deref() }
    }
}
