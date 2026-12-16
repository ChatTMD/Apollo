//! 仅从 Apollo 的 GitHub 正式发行版检查和安装更新。
use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    fs,
    io::{self, Cursor, Read, Write},
    path::Path,
    process::Command,
    ptr::{null, null_mut},
    sync::mpsc,
    time::Duration,
};
use windows_sys::{
    core::w,
    Win32::{Networking::WinHttp::*, UI::WindowsAndMessaging::PostMessageW},
};

const API: &str = "/repos/ChatTMD/Apollo/releases/latest";
const MAX_PACKAGE: usize = 32 * 1024 * 1024;
const NETWORK: &str = "连接失败，点击重试";
const INVALID: &str = "更新包校验失败";
const IO_ERROR: &str = "更新失败，请重试";
type Result<T> = std::result::Result<T, &'static str>;

struct Handle(*mut c_void);
impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() {
            Err(NETWORK)
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

// WinHTTP uses system proxy and certificate validation, including GitHub's HTTPS redirects.
fn get(host: &str, path: &str, limit: usize) -> Result<Vec<u8>> {
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("Apollo-Updater"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, 8000, 10000, 10000, 20000) == 0 {
            return Err(NETWORK);
        }
        let connection = Handle::new(WinHttpConnect(session.0, wide(host).as_ptr(), 443, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let mut status = 0u32;
        let mut size = 4;
        if WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
            || WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut status).cast(),
                &mut size,
                null_mut(),
            ) == 0
            || status != 200
        {
            return Err(NETWORK);
        }
        let mut data = Vec::new();
        let mut block = [0u8; 32768];
        loop {
            let mut n = 0;
            if WinHttpReadData(
                request.0,
                block.as_mut_ptr().cast(),
                block.len() as u32,
                &mut n,
            ) == 0
            {
                return Err(NETWORK);
            }
            if n == 0 {
                return Ok(data);
            }
            if data.len() + n as usize > limit {
                return Err(INVALID);
            }
            data.extend(&block[..n as usize]);
        }
    }
}

#[derive(Clone, Debug)]
struct Release {
    tag: String,
    path: String,
    size: usize,
    digest: String,
}

fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.');
    let mut result = [0; 3];
    for v in &mut result {
        let part = parts.next()?;
        *v = part.parse().ok()?;
        if v.to_string() != part {
            return None;
        }
    }
    parts.next().is_none().then_some(result)
}

fn parse(data: &[u8], current: &str) -> Result<Option<Release>> {
    let json: serde_json::Value = serde_json::from_slice(data).map_err(|_| INVALID)?;
    if json["draft"] != false || json["prerelease"] != false {
        return Err(INVALID);
    }
    let tag = json["tag_name"].as_str().ok_or(INVALID)?;
    let next = tag.strip_prefix('v').and_then(version).ok_or(INVALID)?;
    if next <= version(current).ok_or(INVALID)? {
        return Ok(None);
    }
    let name = format!("Apollo-{tag}-win-x64.zip");
    let path = format!("/ChatTMD/Apollo/releases/download/{tag}/{name}");
    let asset = json["assets"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .find(|a| a["name"] == name)
        .ok_or("暂无可用更新包")?;
    let digest = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .ok_or(INVALID)?;
    let size = asset["size"].as_u64().ok_or(INVALID)?;
    if asset["state"] != "uploaded"
        || asset["browser_download_url"] != format!("https://github.com{path}")
        || !(1..=MAX_PACKAGE as u64).contains(&size)
        || digest.len() != 64
        || !digest.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(INVALID);
    }
    Ok(Some(Release {
        tag: tag.into(),
        path,
        size: size as usize,
        digest: digest.into(),
    }))
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn unpack(release: &Release, data: &[u8]) -> Result<Vec<u8>> {
    if data.len() != release.size || hash(data) != release.digest {
        return Err(INVALID);
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| INVALID)?;
    // Never extract archive paths. Only read the executable into bounded memory.
    let entry = archive.by_name("Apollo.exe").map_err(|_| INVALID)?;
    let size = entry.size();
    if size > 64 * 1024 * 1024 || !entry.is_file() {
        return Err(INVALID);
    }
    let mut bytes = Vec::new();
    entry
        .take(size + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() as u64 != size || !bytes.starts_with(b"MZ") {
        return Err(INVALID);
    }
    Ok(bytes)
}

#[derive(Default)]
pub(super) struct Updater {
    job: Option<mpsc::Receiver<Result<Reply>>>,
    available: Option<Release>,
    message: String,
    pub preview: bool,
}
enum Reply {
    Checked(Option<Release>),
    Downloaded(Vec<u8>),
}

impl Updater {
    pub fn label(&self) -> &str {
        if self.message.is_empty() {
            "检查更新"
        } else {
            &self.message
        }
    }
    pub fn start(&mut self, hwnd: usize, manual: bool) {
        if self.job.is_some() || (!manual && self.preview) {
            return;
        }
        let download = if manual && !self.preview {
            self.available.clone()
        } else {
            None
        };
        self.message = if download.is_some() {
            "正在下载更新"
        } else {
            "正在检查更新"
        }
        .into();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("Apollo update".into())
            .spawn(move || {
                let result = (|| {
                    let body = get("api.github.com", API, 1024 * 1024)?;
                    let latest = parse(&body, env!("CARGO_PKG_VERSION"))?;
                    // Require a fresh click if the release changed since it was offered.
                    if let (Some(offer), Some(release)) = (download, &latest) {
                        if offer.tag == release.tag && offer.digest == release.digest {
                            let zip = get("github.com", &release.path, release.size)?;
                            return unpack(release, &zip).map(Reply::Downloaded);
                        }
                    }
                    Ok(Reply::Checked(latest))
                })();
                let _ = tx.send(result);
                unsafe {
                    PostMessageW(hwnd as _, super::UPDATE_RESULT, manual as usize, 0);
                }
            });
        if worker.is_ok() {
            self.job = Some(rx);
        } else {
            self.message = IO_ERROR.into();
        }
    }
    pub fn finish(&mut self, manual: bool) -> Option<Vec<u8>> {
        let result = self.job.take()?.try_recv().unwrap_or(Err(NETWORK));
        self.available = None;
        self.message = match result {
            Ok(Reply::Checked(Some(release))) => {
                let label = if self.preview {
                    format!("新版 {}（预览）", release.tag)
                } else {
                    format!("更新至 {}", release.tag)
                };
                self.available = Some(release);
                label
            }
            Ok(Reply::Checked(None)) if manual => "已是最新版本".into(),
            Ok(Reply::Checked(None)) => String::new(),
            Ok(Reply::Downloaded(bytes)) => return Some(bytes),
            Err(msg) => {
                if manual {
                    msg.into()
                } else {
                    String::new()
                }
            }
        };
        None
    }
    pub fn failed(&mut self) {
        self.message = "更新失败，请检查权限".into();
    }
}

// Keep all moves on the same volume. MoveFileW refuses to overwrite an existing file.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileW(wide(from).as_ptr(), wide(to).as_ptr())
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn replace(
    exe: &Path,
    bytes: &[u8],
    launch: impl FnOnce(&str) -> io::Result<()>,
) -> io::Result<()> {
    let digest = hash(&fs::read(exe)?);
    let backup = exe.with_file_name(format!(".Apollo-{digest}.old"));
    let staged = exe.with_file_name(format!(".Apollo-{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&staged)?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = (|| {
        written?;
        move_file(exe, &backup)?;
        if let Err(error) = move_file(&staged, exe) {
            move_file(&backup, exe)?;
            return Err(error);
        }
        if let Err(error) = launch(&digest) {
            move_file(exe, &staged)?;
            move_file(&backup, exe)?;
            return Err(error);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}

pub fn install(bytes: &[u8]) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    replace(&exe, bytes, |digest| {
        Command::new(&exe)
            .args(["--updated", digest, &std::process::id().to_string()])
            .spawn()
            .map(|_| ())
    })
}

// Only clean up an old sibling with a matching content hash, after its process exits.
pub fn cleanup() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--updated")) {
        return;
    }
    let Some(digest) = args.next().and_then(|v| v.into_string().ok()) else {
        return;
    };
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    // The previous instance must release its single-instance mutex before we start.
    let Some(pid) = args.next().and_then(|p| p.to_str()?.parse::<u32>().ok()) else {
        return;
    };
    unsafe {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
        };
        let parent = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !parent.is_null() {
            WaitForSingleObject(parent, 30000);
            CloseHandle(parent);
        }
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let backup = exe.with_file_name(format!(".Apollo-{digest}.old"));
    if fs::read(&backup).is_ok_and(|data| hash(&data) == digest) {
        for _ in 0..50 {
            if fs::remove_file(&backup).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn release_data() -> serde_json::Value {
        serde_json::json!({
            "tag_name":"v0.1.10","draft":false,"prerelease":false,
            "assets":[{"name":"Apollo-v0.1.10-win-x64.zip","state":"uploaded","size":100,
                "digest":format!("sha256:{}", "a".repeat(64)),
                "browser_download_url":"https://github.com/ChatTMD/Apollo/releases/download/v0.1.10/Apollo-v0.1.10-win-x64.zip"}]
        })
    }
    #[test]
    fn stable_versions_and_repository_are_checked() {
        let mut data = release_data();
        let check =
            |data: &serde_json::Value, version: &str| parse(data.to_string().as_bytes(), version);
        assert!(check(&data, "0.1.9").unwrap().is_some());
        assert!(check(&data, "0.1.10").unwrap().is_none());
        assert!(check(&data, "0.2.0").unwrap().is_none());
        data["assets"][0]["browser_download_url"] = "https://example.org/Apollo.exe".into();
        assert!(check(&data, "0.1.9").is_err());
        for key in ["prerelease", "draft"] {
            let mut bad = release_data();
            bad[key] = true.into();
            assert!(check(&bad, "0.1.9").is_err());
        }
        assert!(version("0.1.9-beta").is_none());
    }
    #[test]
    fn zip_is_verified_before_extracting_exact_exe() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("Apollo.exe", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"MZsample").unwrap();
        let mut bytes = zip.finish().unwrap().into_inner();
        let mut release = parse(release_data().to_string().as_bytes(), "0.1.1")
            .unwrap()
            .unwrap();
        release.size = bytes.len();
        release.digest = hash(&bytes);
        assert_eq!(unpack(&release, &bytes).unwrap(), b"MZsample");
        bytes[0] ^= 1;
        assert!(unpack(&release, &bytes).is_err());
    }
    #[test]
    fn rollback_on_restart_failure_preserves_unrelated_files() {
        let root = std::env::temp_dir().join(format!(
            "apollo-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let exe = root.join("Apollo.exe");
        fs::write(&exe, b"old").unwrap();
        let backup = root.join(format!(".Apollo-{}.old", hash(b"old")));
        fs::write(&backup, b"unrelated").unwrap();
        assert!(replace(&exe, b"new", |_| Ok(())).is_err());
        assert_eq!(fs::read(&backup).unwrap(), b"unrelated");
        fs::remove_file(&backup).unwrap();
        assert!(replace(&exe, b"new", |_| Err(io::Error::other("spawn"))).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        replace(&exe, b"new", |_| Ok(())).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(fs::read(&backup).unwrap(), b"old");
        fs::remove_file(exe).unwrap();
        fs::remove_file(backup).unwrap();
        fs::remove_dir(root).unwrap();
    }
    #[test]
    #[ignore = "requires live GitHub access"]
    fn live_release() {
        let body = get("api.github.com", API, 1024 * 1024).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        println!("GitHub latest {}", json["tag_name"]);
        let release = parse(&body, "0.1.0").unwrap();
        if let Some(release) = release {
            let zip = get("github.com", &release.path, release.size).unwrap();
            let bytes = unpack(&release, &zip).unwrap();
            println!("Verified {} bytes, SHA-256 {}", bytes.len(), hash(&bytes));
        }
    }
}
