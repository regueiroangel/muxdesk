use serde::{Deserialize, Serialize};
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolInfo {
    pub name: String,
    pub available: bool,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAvailability {
    pub ffmpeg: ToolInfo,
    pub ffprobe: ToolInfo,
    pub mkvmerge: ToolInfo,
    pub alass: ToolInfo,
}

impl ToolAvailability {
    /// Detect external optional tools (`ffmpeg`, `ffprobe`, `mkvmerge`, `alass`) on PATH.
    pub fn detect() -> Self {
        let ffmpeg = probe_tool("ffmpeg", &["ffmpeg"], "-version");
        let ffprobe = probe_tool("ffprobe", &["ffprobe"], "-version");
        let mkvmerge = probe_tool("mkvmerge", &["mkvmerge"], "--version");
        let alass = probe_tool("alass", &["alass", "alass-cli"], "--version");
        Self {
            ffmpeg,
            ffprobe,
            mkvmerge,
            alass,
        }
    }

    /// Detect external tools on PATH without spawning `--version` subprocesses.
    pub fn detect_fast() -> Self {
        let ffmpeg = probe_tool_path_only("ffmpeg", &["ffmpeg"]);
        let ffprobe = probe_tool_path_only("ffprobe", &["ffprobe"]);
        let mkvmerge = probe_tool_path_only("mkvmerge", &["mkvmerge"]);
        let alass = probe_tool_path_only("alass", &["alass", "alass-cli"]);
        Self {
            ffmpeg,
            ffprobe,
            mkvmerge,
            alass,
        }
    }

    pub fn can_remux_mkv(&self) -> bool {
        self.mkvmerge.available || self.ffmpeg.available
    }

    pub fn can_remux_general(&self) -> bool {
        self.ffmpeg.available
    }

    pub fn preferred_remux_engine(&self, is_mkv: bool) -> Option<&'static str> {
        if is_mkv && self.mkvmerge.available {
            Some("mkvmerge")
        } else if self.ffmpeg.available {
            Some("ffmpeg")
        } else {
            None
        }
    }

    pub fn missing_tools(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if !self.ffmpeg.available {
            missing.push("ffmpeg");
        }
        if !self.mkvmerge.available {
            missing.push("mkvmerge");
        }
        if !self.alass.available {
            missing.push("alass");
        }
        missing
    }
}

fn probe_tool_path_only(display_name: &str, candidates: &[&str]) -> ToolInfo {
    for candidate in candidates {
        if let Some(path) = find_in_path(candidate) {
            return ToolInfo {
                name: display_name.to_string(),
                available: true,
                path: Some(path),
                version: None,
            };
        }
    }
    ToolInfo {
        name: display_name.to_string(),
        available: false,
        path: None,
        version: None,
    }
}

fn probe_tool(display_name: &str, candidates: &[&str], version_flag: &str) -> ToolInfo {
    for candidate in candidates {
        if let Some(path) = find_in_path(candidate) {
            let version = Command::new(&path)
                .arg(version_flag)
                .output()
                .ok()
                .and_then(|out| {
                    let text = if !out.stdout.is_empty() {
                        String::from_utf8_lossy(&out.stdout).into_owned()
                    } else {
                        String::from_utf8_lossy(&out.stderr).into_owned()
                    };
                    text.lines()
                        .next()
                        .map(|line| line.trim().to_string())
                        .filter(|s| !s.is_empty())
                });
            return ToolInfo {
                name: display_name.to_string(),
                available: true,
                path: Some(path),
                version,
            };
        }
    }
    ToolInfo {
        name: display_name.to_string(),
        available: false,
        path: None,
        version: None,
    }
}

pub fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let full = dir.join(binary);
        if is_executable(&full) {
            return Some(full);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{binary}.exe"));
            if is_executable(&exe) {
                return Some(exe);
            }
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}
