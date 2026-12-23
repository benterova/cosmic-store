// SPDX-License-Identifier: GPL-3.0-only

//! What an installation really costs, and how much room there is for it.

use std::{collections::BTreeMap, ffi::CString, os::unix::ffi::OsStrExt, path::Path};

/// Below this much free space after an installation the store warns.
pub const RESERVE: u64 = 2 * 1000 * 1000 * 1000;

/// Unused runtimes below this size do not deserve a question after an uninstallation.
pub const WORTH_ASKING: u64 = 20 * 1000 * 1000;

/// Flatpak fetches only the configured languages of a `.Locale` extension, but reports the size of all of them.
/// This is the part that one language usually has.
const LOCALE_SHARE: u64 = 25;

/// One step of a planned Flatpak transaction.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Step {
    /// `app/org.kde.krita/aarch64/stable`
    pub ref_: String,
    pub download: u64,
    pub installed: u64,
    /// Size of the version on the disk that this step replaces, zero for a new installation
    pub replaces: u64,
}

impl Step {
    fn name(&self) -> &str {
        self.ref_.split('/').nth(1).unwrap_or(&self.ref_)
    }

    fn is_locale(&self) -> bool {
        self.name().ends_with(".Locale")
    }

    /// A runtime that applications share, not an extension like translations or codecs
    fn is_platform(&self) -> bool {
        self.ref_.starts_with("runtime/")
            && (self.name().ends_with(".Platform") || self.name().ends_with(".Sdk"))
    }
}

/// The cost of a whole transaction.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Estimate {
    pub download: u64,
    /// Space that the transaction takes for good
    pub installed: u64,
    /// The part of `installed` that is not the application itself
    pub shared: u64,
    /// Names of runtimes that have to be installed first
    pub runtimes: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    Fits,
    /// It fits, but leaves less than [`RESERVE`]
    Tight,
    TooLarge,
}

impl Estimate {
    pub fn new(steps: &[Step], languages: u64) -> Self {
        let mut this = Self::default();
        for step in steps {
            let part = |size: u64| {
                if step.is_locale() {
                    (size / LOCALE_SHARE)
                        .saturating_mul(languages.max(1))
                        .min(size)
                } else {
                    size
                }
            };
            this.download += part(step.download);
            let grows = part(step.installed.saturating_sub(step.replaces));
            this.installed += grows;
            if step.ref_.starts_with("runtime/") {
                this.shared += grows;
            }
            if step.is_platform() && step.replaces == 0 {
                this.runtimes.push(step.name().to_string());
            }
        }
        this
    }

    pub fn verdict(&self, free: u64) -> Verdict {
        // While it is being installed, a download can lie on the disk next to its unpacked files.
        if self.installed.saturating_add(self.download) > free {
            Verdict::TooLarge
        } else if free - self.installed < RESERVE {
            Verdict::Tight
        } else {
            Verdict::Fits
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Space {
    pub free: u64,
    pub total: u64,
}

impl Space {
    /// The file system that holds `path`, or the nearest parent that exists
    pub fn of(path: &Path) -> Option<Self> {
        let path = path.ancestors().find(|x| x.exists())?;
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: `path` is a valid C string and `stat` is written before it is read.
        let stat = unsafe {
            if libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
                return None;
            }
            stat.assume_init()
        };
        let block = stat.f_frsize as u64;
        Some(Self {
            free: stat.f_bavail as u64 * block,
            total: stat.f_blocks as u64 * block,
        })
    }

    pub fn used_part(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        (self.total.saturating_sub(self.free)) as f32 / self.total as f32
    }

    pub fn is_tight(&self) -> bool {
        self.free < RESERVE
    }
}

/// What one Flatpak installation holds.
#[derive(Clone, Debug, Default)]
pub struct Usage {
    /// Size by application id
    pub apps: BTreeMap<String, u64>,
    /// `(ref, size, unused)`, largest first
    pub runtimes: Vec<(String, u64, bool)>,
}

impl Usage {
    pub fn unused(&self) -> u64 {
        self.runtimes.iter().filter(|x| x.2).map(|x| x.1).sum()
    }

    pub fn shared(&self) -> u64 {
        self.runtimes.iter().map(|x| x.1).sum()
    }
}

/// Space that the files below `path` take, without following links or leaving the file system.
pub fn directory_size(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let Ok(root) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    let mut size = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                if meta.dev() == root.dev() {
                    stack.push(entry.path());
                }
            } else {
                size += meta.blocks() * 512;
            }
        }
    }
    size
}

/// `1.4 GB`, `320 MB`, `12 KB`, with decimal units as Flatpak and the disk makers use them
pub fn format_size(size: u64) -> String {
    const UNITS: &[(u64, &str)] = &[(1_000_000_000, "GB"), (1_000_000, "MB"), (1_000, "KB")];
    for (i, &(unit, name)) in UNITS.iter().enumerate() {
        if size >= unit {
            let value = size as f64 / unit as f64;
            if value >= 9.95 {
                // 999.6 MB must not become "1000 MB"
                if value.round() >= 1000.0 && i > 0 {
                    return format!("1.0 {}", UNITS[i - 1].1);
                }
                return format!("{value:.0} {name}");
            }
            return format!("{value:.1} {name}");
        }
    }
    format!("{size} B")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1_000_000;

    fn step(ref_: &str, download: u64, installed: u64, replaces: u64) -> Step {
        Step {
            ref_: ref_.into(),
            download: download * MB,
            installed: installed * MB,
            replaces: replaces * MB,
        }
    }

    #[test]
    fn counts_missing_runtimes_and_one_language() {
        let steps = [
            step("runtime/org.kde.Platform.Locale/aarch64/6.11", 100, 400, 0),
            step("runtime/org.kde.Platform/aarch64/6.11", 300, 900, 0),
            step("app/org.kde.krita/aarch64/stable", 260, 650, 0),
        ];
        let cost = Estimate::new(&steps, 1);
        assert_eq!(cost.download, 564 * MB);
        assert_eq!(cost.installed, 1566 * MB);
        assert_eq!(cost.shared, 916 * MB);
        assert_eq!(cost.runtimes, ["org.kde.Platform"]);
        // All languages never cost more than the whole extension
        assert_eq!(Estimate::new(&steps[..1], 90).installed, 400 * MB);
    }

    #[test]
    fn updates_only_count_the_difference() {
        let steps = [
            step("app/a.b.C/aarch64/stable", 20, 110, 100),
            step("runtime/org.kde.Platform/aarch64/6.11", 50, 890, 900),
        ];
        let cost = Estimate::new(&steps, 1);
        assert_eq!(cost.installed, 10 * MB);
        assert_eq!(cost.download, 70 * MB);
        assert!(cost.runtimes.is_empty());
    }

    #[test]
    fn verdicts() {
        let cost = Estimate {
            download: 300 * MB,
            installed: 1000 * MB,
            ..Default::default()
        };
        assert_eq!(cost.verdict(1200 * MB), Verdict::TooLarge);
        assert_eq!(cost.verdict(2500 * MB), Verdict::Tight);
        assert_eq!(cost.verdict(38_000 * MB), Verdict::Fits);
        assert_eq!(cost.verdict(0), Verdict::TooLarge);
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1_300_000), "1.3 MB");
        assert_eq!(format_size(647_400_000), "647 MB");
        assert_eq!(format_size(999_700_000), "1.0 GB");
        assert_eq!(format_size(38_200_000_000), "38 GB");
        assert_eq!(format_size(9_960_000), "10 MB");
    }
}
