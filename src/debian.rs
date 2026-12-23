// SPDX-License-Identifier: GPL-3.0-only

//! Finds out whether the distribution has an application as a package, too, and what that would take. A package shares
//! its libraries with the system, so it can be much smaller than a Flatpak that brings a runtime. Only `apt-cache` and
//! a dry run of `apt-get` are used: both work without rights, change nothing and stay offline.

use std::process::{Command, Stdio};

use crate::storage::Estimate;

/// The package has to save this much to be worth a line
const WORTH: u64 = 300 * 1000 * 1000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Package {
    pub name: String,
    pub download: u64,
    pub installed: u64,
}

impl Package {
    /// Much smaller than the Flatpak with everything that it brings
    pub fn is_better_than(&self, cost: &Estimate) -> bool {
        self.installed.saturating_add(WORTH) < cost.installed && self.installed < cost.installed / 2
    }
}

/// Whether a package could make a difference at all
pub fn is_worth_a_look(cost: &Estimate) -> bool {
    cost.installed > WORTH
}

/// Names that a package of this application may have, best first
fn candidates(id: &str) -> Vec<String> {
    let last = id.rsplit('.').next().unwrap_or(id).replace('_', "-");
    let mut dashed = String::new();
    let mut before = '-';
    for c in last.chars() {
        if c.is_uppercase() && (before.is_lowercase() || before.is_ascii_digit()) {
            dashed.push('-');
        }
        dashed.extend(c.to_lowercase());
        before = c;
    }
    let mut names = vec![last.to_lowercase(), dashed];
    names.dedup();
    names.retain(|x| {
        x.len() > 1
            && x.starts_with(|c: char| c.is_ascii_alphanumeric())
            && x.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    });
    names
}

/// `https://www.Krita.org/en/` becomes `krita.org/en`
fn normalize(url: &str) -> String {
    let url = url.trim().to_lowercase();
    let url = url.split_once("://").map_or(url.as_str(), |x| x.1);
    let url = url.strip_prefix("www.").unwrap_or(url);
    url.trim_end_matches('/').to_string()
}

/// Whether two addresses belong to the same project. Different programs often have the same name.
fn same_project(a: &str, b: &str) -> bool {
    let (a, b) = (normalize(a), normalize(b));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let (host_a, host_b) = (a.split('/').next(), b.split('/').next());
    // Everybody has a page on these
    let shared = [
        "github.com",
        "gitlab.com",
        "codeberg.org",
        "sourceforge.net",
        "apps.kde.org",
    ];
    host_a == host_b && !host_a.is_some_and(|x| shared.contains(&x))
}

/// The value of a field in the output of `apt-cache show`
fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|x| x.strip_prefix(name)?.strip_prefix(": "))
}

/// Reads "Need to get 315 MB of archives." and "After this operation, 1058 MB of additional disk space will be used."
fn parse_sizes(text: &str) -> Option<(u64, u64)> {
    let mut download = None;
    let mut installed = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Need to get ") {
            // "12.3 MB/45.6 MB of archives" if a part is there already
            download = parse_size(rest.split(['/']).next()?);
        } else if let Some(rest) = line.strip_prefix("After this operation, ") {
            installed = if rest.contains("will be used") {
                parse_size(rest)
            } else {
                Some(0)
            };
        }
    }
    Some((download?, installed?))
}

fn parse_size(text: &str) -> Option<u64> {
    let mut words = text.split_whitespace();
    let value: f64 = words.next()?.replace(',', "").parse().ok()?;
    let unit = match words.next()? {
        "B" => 1.0,
        "kB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        _ => return None,
    };
    Some((value * unit) as u64)
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The package of an application, if there is one that is not installed yet. Takes a second or two.
pub fn find(id: &str, homepages: &[String]) -> Option<Package> {
    let name = candidates(id).into_iter().find(|name| {
        run("apt-cache", &["show", "--no-all-versions", "--", name]).is_some_and(|text| {
            field(&text, "Homepage").is_some_and(|x| homepages.iter().any(|y| same_project(x, y)))
        })
    })?;
    let text = run(
        "apt-get",
        &[
            "install",
            "--no-install-recommends",
            "--print-uris",
            "-y",
            "--",
            &name,
        ],
    )?;
    let (download, installed) = parse_sizes(&text)?;
    Some(Package {
        name,
        download,
        installed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(candidates("org.kde.krita"), ["krita"]);
        assert_eq!(candidates("com.moonlight_stream.Moonlight"), ["moonlight"]);
        assert_eq!(
            candidates("a.b.DrawingBoard2D"),
            ["drawingboard2d", "drawing-board2-d"]
        );
        // Nothing that apt could take for something else
        assert!(candidates("a.b.x;y").is_empty());
        assert!(candidates("a.b.-o").is_empty());
    }

    #[test]
    fn projects() {
        assert!(same_project(
            "https://krita.org/",
            "https://www.krita.org/en/"
        ));
        assert!(same_project(
            "https://github.com/a/b/",
            "http://github.com/a/b"
        ));
        assert!(!same_project(
            "https://github.com/a/b",
            "https://github.com/c/b"
        ));
        assert!(!same_project("", ""));
    }

    #[test]
    fn sizes() {
        let text = "0 upgraded, 426 newly installed.\nNeed to get 315 MB of archives.\n\
                    After this operation, 1058 MB of additional disk space will be used.\n";
        assert_eq!(parse_sizes(text), Some((315_000_000, 1_058_000_000)));
        let text = "Need to get 1,234 kB/5,000 kB of archives.\n\
                    After this operation, 12 kB disk space will be freed.\n";
        assert_eq!(parse_sizes(text), Some((1_234_000, 0)));
        assert_eq!(parse_sizes("E: Unable to locate package"), None);
    }

    #[test]
    fn only_a_big_difference_counts() {
        let package = Package {
            name: "tsukimi".into(),
            download: 10_000_000,
            installed: 60_000_000,
        };
        let cost = |installed| Estimate {
            installed,
            ..Default::default()
        };
        assert!(package.is_better_than(&cost(2_900_000_000)));
        assert!(!package.is_better_than(&cost(200_000_000)));
    }
}
