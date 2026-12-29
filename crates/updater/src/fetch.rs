//! Bounded HTTP downloads with resume.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use udm_core::{Error, ErrorKind, OpContext, Phase, Progress, Result};
use ureq::Agent;
use ureq::http::Uri;

use crate::release::{Channel, Digests, ReleaseManifest};

/// For the release description, which is tiny.
const SMALL_FILE_TIMEOUT: Duration = Duration::from_secs(60);
const RELEASES_URL: &str = "https://github.com/ahmad-fatayerji/Universal-Distribution-Manager/releases/";

/// Where releases are published: a folder URL laid out as GitHub lays out the
/// releases of a project.
///
/// The signed description of the newest release lies at a fixed place. For
/// finished versions that is the release GitHub calls the latest. It never calls
/// a pre-release that, so the description of the newest early version lies in a
/// release of its own, under the fixed tag `early`. The program itself always
/// comes from the release of its version, whose files stay as they are while a
/// newer version is published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSource {
    releases: String,
}

impl Default for UpdateSource {
    /// The project's GitHub releases.
    fn default() -> Self {
        Self { releases: RELEASES_URL.into() }
    }
}

impl UpdateSource {
    /// Accepts `https` URLs. Plain `http` is accepted for this computer only,
    /// which is useful for trying out a release before publishing it.
    pub fn new(url: &str) -> Result<Self> {
        let refused = || Error::new(ErrorKind::Unsupported, "updates need an https address");
        let uri: Uri = url.parse().map_err(|_| refused())?;
        let authority = uri.authority().ok_or_else(refused)?.as_str();
        let local = matches!(uri.host(), Some("127.0.0.1" | "localhost" | "[::1]"));
        let allowed = match uri.scheme_str() {
            Some("https") => true,
            Some("http") => local,
            _ => false,
        };
        if !allowed || authority.contains('@') || uri.query().is_some() || url.contains('#') {
            return Err(refused());
        }
        Ok(Self { releases: format!("{}/", url.trim_end_matches('/')) })
    }

    fn agent(&self, limit: Option<Duration>) -> Agent {
        Agent::config_builder()
            .timeout_global(limit)
            .https_only(self.releases.starts_with("https:"))
            .max_redirects(5)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            // Also how long cancelling may take when nothing arrives any more.
            .timeout_per_read(Some(Duration::from_secs(20)))
            .build()
            .into()
    }

    /// Asks for `path` below the releases, from byte `from` on.
    fn get(&self, path: &str, from: u64, limit: Option<Duration>) -> Result<ureq::http::Response<ureq::Body>> {
        let url = format!("{}{path}", self.releases);
        // The bytes must arrive as published, so no transfer compression.
        let mut request = self.agent(limit).get(&url).header("Accept-Encoding", "identity");
        if from > 0 {
            request = request.header("Range", format!("bytes={from}-"));
        }
        request.call().map_err(|e| Error::new(ErrorKind::Network, format!("could not reach the update server: {e}")))
    }

    /// The signed description of the newest release of `channel`, refusing
    /// anything longer than `limit`.
    pub(crate) fn description(&self, channel: Channel, limit: u64) -> Result<Vec<u8>> {
        let release = match channel {
            Channel::Stable => "latest/download",
            Channel::Beta => "download/early",
        };
        let response = self.get(&format!("{release}/{}", channel.file_name()), 0, Some(SMALL_FILE_TIMEOUT))?;
        expect_success(response.status().as_u16(), "no published release was found")?;
        let mut out = Vec::new();
        response.into_body().into_reader().take(limit + 1).read_to_end(&mut out).map_err(interrupted)?;
        if out.len() as u64 > limit {
            return Err(Error::new(ErrorKind::LimitExceeded, "the update server sent too much data"));
        }
        Ok(out)
    }

    /// Downloads and verifies the file of `release` into `folder`, continuing a
    /// partial one from an earlier attempt. The returned file has the promised
    /// size and both hashes.
    pub(crate) fn artifact(&self, release: &ReleaseManifest, folder: &Path, ctx: &OpContext) -> Result<PathBuf> {
        let artifact = &release.artifact;
        fs::create_dir_all(folder).map_err(Error::io("could not create", folder))?;
        remove_others(folder, &artifact.name)?;
        let done = folder.join(&artifact.name);
        if let Ok(file) = File::open(&done) {
            let mut digests = Digests::default();
            digests.read(file, || ctx.check())?;
            if digests.matches(artifact) {
                return Ok(done);
            }
        }
        let part = folder.join(format!("{}.part", artifact.name));
        loop {
            let (digests, resumed) = self.continue_download(release, &part, ctx)?;
            if digests.matches(artifact) {
                udm_platform::replace_file(&part, &done)?;
                return Ok(done);
            }
            fs::remove_file(&part).map_err(Error::io("could not delete", &part))?;
            // A stale partial file explains a mismatch once; a fresh download
            // that does not match means the published file is wrong.
            if !resumed {
                return Err(Error::new(ErrorKind::Corrupted, "the downloaded update is not the published file"));
            }
        }
    }

    /// Completes the partial file. Returns the digests of all of it and whether
    /// any of it came from an earlier attempt.
    fn continue_download(&self, release: &ReleaseManifest, part: &Path, ctx: &OpContext) -> Result<(Digests, bool)> {
        let artifact = &release.artifact;
        let write = |e| Error::io("could not save", part)(e);
        let mut file =
            OpenOptions::new().read(true).write(true).create(true).truncate(false).open(part).map_err(write)?;
        let mut digests = Digests::default();
        if file.metadata().map_err(write)?.len() > artifact.size {
            file.set_len(0).map_err(write)?;
        }
        digests.read(&mut file, || ctx.check())?;
        let mut resumed = digests.len > 0;
        if digests.len == artifact.size {
            return Ok((digests, resumed));
        }

        let path = format!("download/v{}/{}", release.version, artifact.name);
        let response = self.get(&path, digests.len, None)?;
        let status = response.status().as_u16();
        let range = response.headers().get("content-range").and_then(|v| v.to_str().ok());
        let continues = status == 206 && range.is_some_and(|r| r.starts_with(&format!("bytes {}-", digests.len)));
        if !continues {
            if resumed && matches!(status, 200 | 206 | 416) {
                // The server will not continue here: start over.
                file.set_len(0).map_err(write)?;
                io::Seek::rewind(&mut file).map_err(write)?;
                digests = Digests::default();
                resumed = false;
                if status != 200 {
                    drop(file);
                    return self.continue_download(release, part, ctx);
                }
            } else {
                expect_success(status, "this update is no longer offered; please check for updates again")?;
            }
        }

        let mut reader = response.into_body().into_reader();
        let mut buffer = vec![0u8; 256 * 1024];
        let mut progress = Progress::new(Phase::Downloading);
        progress.total_bytes = Some(artifact.size);
        loop {
            ctx.check()?;
            let read = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(interrupted(e)),
            };
            if digests.len + read as u64 > artifact.size {
                fs::remove_file(part).map_err(write)?;
                return Err(Error::new(ErrorKind::Corrupted, "the update server sent more than the published size"));
            }
            file.write_all(&buffer[..read]).map_err(write)?;
            digests.update(&buffer[..read]);
            progress.done_bytes = digests.len;
            ctx.report(progress.clone());
        }
        if digests.len < artifact.size {
            return Err(Error::new(ErrorKind::Network, "the download ended early; it will continue next time"));
        }
        file.sync_all().map_err(write)?;
        Ok((digests, resumed))
    }
}

/// Downloads of other releases will never be finished or installed.
fn remove_others(folder: &Path, keep: &str) -> Result<()> {
    let part = format!("{keep}.part");
    for entry in fs::read_dir(folder).map_err(Error::io("could not list", folder))? {
        let entry = entry.map_err(Error::io("could not list", folder))?;
        if entry.file_name() != keep && entry.file_name() != part.as_str() {
            fs::remove_file(entry.path()).map_err(Error::io("could not delete", entry.path()))?;
        }
    }
    Ok(())
}

fn interrupted(error: io::Error) -> Error {
    Error::new(ErrorKind::Network, format!("the download was interrupted: {error}"))
}

fn expect_success(status: u16, missing: &str) -> Result<()> {
    match status {
        200 => Ok(()),
        404 => Err(Error::new(ErrorKind::NotFound, missing)),
        other => Err(Error::new(ErrorKind::Network, format!("the update server answered with status {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_this_computer() {
        for good in ["https://example.com/releases", "http://127.0.0.1:8000/x/", "http://localhost/", "http://[::1]:5/"]
        {
            assert!(UpdateSource::new(good).is_ok(), "{good}");
        }
        for bad in [
            "http://example.com/",
            "http://127.0.0.1.example.com/",
            "http://127.0.0.1@example.com/",
            "ftp://127.0.0.1/",
            "file:///c:/x",
            "https://example.com/?a=1",
            "releases",
        ] {
            assert!(UpdateSource::new(bad).is_err(), "{bad}");
        }
        assert_eq!(UpdateSource::new(RELEASES_URL).unwrap(), UpdateSource::default());
    }
}
