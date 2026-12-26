//! Finding and loading GStreamer. The server is built without it, so it can be missing, and it
//! can be in a folder of its own.

use super::config::Config;
use super::ffi::Functions;
use libloading::Library;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[cfg(windows)]
const LIBRARIES: [&[&str]; 3] = [&["libglib-2.0-0.dll"], &["libgstreamer-1.0-0.dll"], &["libgstapp-1.0-0.dll"]];
#[cfg(target_os = "macos")]
const LIBRARIES: [&[&str]; 3] = [
    &["libglib-2.0.0.dylib", "libglib-2.0.dylib"],
    &["libgstreamer-1.0.0.dylib", "libgstreamer-1.0.dylib"],
    &["libgstapp-1.0.0.dylib", "libgstapp-1.0.dylib"],
];
#[cfg(not(any(windows, target_os = "macos")))]
const LIBRARIES: [&[&str]; 3] = [&["libglib-2.0.so.0"], &["libgstreamer-1.0.so.0"], &["libgstapp-1.0.so.0"]];

#[cfg(windows)]
const USUAL_FOLDERS: &[&str] = &[r"C:\Program Files\gstreamer\1.0\mingw_x86_64", r"C:\gstreamer\1.0\mingw_x86_64"];
#[cfg(target_os = "macos")]
const USUAL_FOLDERS: &[&str] = &["/Library/Frameworks/GStreamer.framework/Versions/1.0", "/opt/homebrew", "/usr/local"];
#[cfg(not(any(windows, target_os = "macos")))]
const USUAL_FOLDERS: &[&str] = &["/usr", "/usr/local", "/opt/gstreamer", "/opt/gstreamer/1.0"];

/// The system itself knows where the parts of a GStreamer in this folder are.
const SYSTEM_FOLDER: &str = "/usr";

const LIBRARY_PATH: &str = if cfg!(target_os = "macos") { "DYLD_LIBRARY_PATH" } else { "LD_LIBRARY_PATH" };

pub struct Libraries {
    pub glib: Library,
    pub gstreamer: Library,
    pub app: Library,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub micro: u32,
    /// Not 0 in versions that are not released
    pub nano: u32,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.micro)?;
        if self.nano == 0 { Ok(()) } else { write!(f, ".{}", self.nano) }
    }
}

impl Version {
    /// From the settings, where 1.22 is a number.
    pub fn from_config(version: f64) -> Self {
        let major = version as u32;
        let minor = ((version - f64::from(major)) * 100.0).round() as u32;
        Self { major: major + minor / 100, minor: minor % 100, micro: 0, nano: 0 }
    }

    pub fn as_config(self) -> f64 {
        f64::from(self.major) + f64::from(self.minor) / 100.0
    }

    pub fn at_least(self, major: u32, minor: u32) -> bool {
        (self.major, self.minor) >= (major, minor)
    }
}

/// GStreamer, ready to be used
pub struct Runtime {
    pub api: Functions,
    pub version: Version,
    /// The functions are in them
    _libraries: Libraries,
}

static RUNTIME: OnceLock<Result<Runtime, String>> = OnceLock::new();

/// The folders that [`configure`] has set the environment for.
static FOLDERS: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// GStreamer if it has been loaded.
pub fn loaded() -> Option<&'static Runtime> {
    RUNTIME.get()?.as_ref().ok()
}

/// Loads GStreamer at the first call, which may take seconds while it looks at its plugins. It is
/// never unloaded, and a failure is final too.
pub fn load(config: &Config) -> Result<&'static Runtime, &'static str> {
    let runtime = RUNTIME.get_or_init(|| {
        let folders = FOLDERS.get().cloned().unwrap_or_else(|| folders(&config.gst_path));
        start(&folders)
            .inspect(|runtime| tracing::info!("[GStreamer] loaded version {}", runtime.version))
            .inspect_err(|err| tracing::error!("[GStreamer] cannot be loaded: {err}"))
    });
    runtime.as_ref().map_err(String::as_str)
}

/// The version that is loaded, or that in the settings.
pub fn version(config: &Config) -> Version {
    loaded().map_or_else(|| Version::from_config(config.gst_version), |runtime| runtime.version)
}

fn start(folders: &[PathBuf]) -> Result<Runtime, String> {
    let libraries = open_libraries(folders)?;
    // SAFETY: these are the libraries of GLib and GStreamer, and they stay in the same structure
    let api = unsafe { Functions::load(&libraries) }.map_err(|err| format!("load gstreamer runtime: {err}"))?;
    // the plugins look at the functions of the library too, so it must not be unloaded any more
    let runtime = Runtime { api, version: Version::from_config(0.0), _libraries: libraries };
    if let Err(err) = runtime.api.init() {
        std::mem::forget(runtime);
        return Err(err);
    }
    let [major, minor, micro, nano] = runtime.api.version();
    Ok(Runtime { version: Version { major, minor, micro, nano }, ..runtime })
}

fn open_libraries(folders: &[PathBuf]) -> Result<Libraries, String> {
    let mut failures = Vec::new();
    for folder in folders {
        match open_from(&library_folders(folder)) {
            Ok(libraries) => return Ok(libraries),
            Err(err) => failures.push(format!("{}: {err}", folder.display())),
        }
    }
    open_from(&[PathBuf::new()]).map_err(|err| {
        failures.push(format!("system search path: {err}"));
        format!("load gstreamer runtime: {}", failures.join("; "))
    })
}

/// Opens the libraries from one of the folders each. An empty folder stands for all that the
/// system knows.
fn open_from(folders: &[PathBuf]) -> Result<Libraries, String> {
    let open = |names: &[&str]| {
        let mut failure = String::new();
        for path in names.iter().flat_map(|name| folders.iter().map(move |folder| folder.join(name))) {
            match open_library(&path) {
                Ok(library) => return Ok(library),
                Err(err) => failure = format!("load {}: {err}", path.display()),
            }
        }
        Err(failure)
    };
    Ok(Libraries { glib: open(LIBRARIES[0])?, gstreamer: open(LIBRARIES[1])?, app: open(LIBRARIES[2])? })
}

/// The plugins of GStreamer need the symbols of its libraries.
#[cfg(unix)]
fn open_library(path: &Path) -> Result<Library, libloading::Error> {
    use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_NOW};
    // SAFETY: GLib and GStreamer may be loaded at any time
    unsafe { Library::open(Some(path), RTLD_NOW | RTLD_GLOBAL) }.map(Into::into)
}

#[cfg(windows)]
fn open_library(path: &Path) -> Result<Library, libloading::Error> {
    use libloading::os::windows::{LOAD_WITH_ALTERED_SEARCH_PATH, Library};
    // other libraries are looked for next to this one, which needs a full path
    let flags = if path.is_absolute() { LOAD_WITH_ALTERED_SEARCH_PATH } else { 0 };
    // SAFETY: GLib and GStreamer may be loaded at any time
    unsafe { Library::load_with_flags(path, flags) }.map(Into::into)
}

// ----- folders

/// Where libraries may be inside a folder of GStreamer.
fn library_folders(folder: &Path) -> Vec<PathBuf> {
    if cfg!(windows) {
        return vec![folder.join("bin")];
    }
    let mut names = vec!["lib".to_owned(), "lib64".to_owned()];
    names.extend([std::env::consts::ARCH, "x86_64", "aarch64"].map(|arch| format!("lib/{arch}-linux-gnu")));
    names.iter().map(|name| folder.join(name)).collect()
}

fn has_gstreamer(folder: &Path) -> bool {
    library_folders(folder).iter().any(|dir| LIBRARIES[1].iter().any(|name| dir.join(name).is_file()))
}

/// All folders with GStreamer, that of the user first.
pub fn folders(of_user: &str) -> Vec<PathBuf> {
    let next_to_server = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("gst-lib")));
    let candidates = Some(PathBuf::from(of_user)).filter(|path| !path.as_os_str().is_empty()).into_iter();
    let candidates = candidates.chain(USUAL_FOLDERS.iter().map(PathBuf::from)).chain(next_to_server.filter(|_| cfg!(windows)));
    let mut folders: Vec<PathBuf> = Vec::new();
    for folder in candidates {
        if has_gstreamer(&folder) && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}

/// Whether the library is in one of the known places.
pub fn is_found(config: &Config) -> bool {
    loaded().is_some() || !folders(&config.gst_path).is_empty()
}

/// Puts folders in front of a list such as `PATH`.
fn prepend(name: &str, folders: impl IntoIterator<Item = PathBuf>) -> Option<OsString> {
    let current = std::env::var_os(name).unwrap_or_default();
    let mut list: Vec<PathBuf> = folders.into_iter().filter(|folder| folder.is_dir()).collect();
    if list.is_empty() {
        return None;
    }
    for folder in std::env::split_paths(&current).filter(|path| !path.as_os_str().is_empty()) {
        if !list.contains(&folder) {
            list.push(folder);
        }
    }
    std::env::join_paths(list).ok()
}

/// The variables that a GStreamer in this folder needs to find its parts. `extra` are more folders
/// that may have plugins of TorrServer, such as `hdrtonemap`.
pub fn environment(folder: Option<&Path>, extra: &[PathBuf]) -> Vec<(&'static str, OsString)> {
    let mut variables = Vec::new();
    let mut set = |name, value: Option<OsString>| variables.extend(value.map(|value| (name, value)));
    let plugins: Vec<PathBuf> =
        folder.into_iter().chain(extra.iter().map(PathBuf::as_path)).map(|folder| folder.join("torrserver-plugins")).collect();
    set("GST_PLUGIN_PATH", prepend("GST_PLUGIN_PATH", plugins.clone()));
    let Some(folder) = folder.filter(|folder| *folder != Path::new(SYSTEM_FOLDER)) else { return variables };
    set("PATH", prepend("PATH", [folder.join("bin")].into_iter().chain(plugins)));
    if !cfg!(windows) {
        set(LIBRARY_PATH, prepend(LIBRARY_PATH, library_folders(folder)));
    }
    let lib = if cfg!(windows) { vec![folder.join("lib")] } else { library_folders(folder) };
    set("GST_PLUGIN_SYSTEM_PATH_1_0", lib.iter().map(|lib| lib.join("gstreamer-1.0")).find(|path| path.is_dir()).map(Into::into));
    let scanner = format!("gstreamer-1.0/gst-plugin-scanner{}", std::env::consts::EXE_SUFFIX);
    let scanners = ["libexec", "lib", "lib64"].map(|name| folder.join(name).join(&scanner));
    set("GST_PLUGIN_SCANNER", scanners.into_iter().find(|path| path.is_file()).map(Into::into));
    variables
}

/// GStreamer looks for a proxy in the settings of the desktop, and complains if there are none.
pub fn without_desktop() -> Option<(&'static str, OsString)> {
    let name = "GSETTINGS_BACKEND";
    std::env::var_os(name).is_none().then(|| (name, "memory".into()))
}

/// Tells GStreamer by environment variables where its parts are. `of_user` is the folder from the
/// settings.
///
/// # Safety
/// No other thread may be running: C libraries read the environment without a lock.
pub unsafe fn configure(of_user: &str) {
    let folders = FOLDERS.get_or_init(|| folders(of_user));
    let mut variables = environment(folders.first().map(PathBuf::as_path), folders.get(1..).unwrap_or_default());
    variables.extend(without_desktop());
    if std::env::var_os("GST_REGISTRY").is_none() {
        variables.extend(registry().map(|path| ("GST_REGISTRY", path.into_os_string())));
    }
    for (name, value) in variables {
        // SAFETY: the caller guarantees it
        unsafe { std::env::set_var(name, value) };
    }
}

/// The file in which GStreamer remembers its plugins. It says which libraries to load, so one
/// that another user has put there must not be used. A file of our own is made at once, and then
/// nobody else can.
fn registry() -> Option<PathBuf> {
    let path = std::env::temp_dir().join("torrserver-gstreamer-registry.bin");
    let _ = std::fs::OpenOptions::new().write(true).create_new(true).open(&path);
    is_own_file(&path).then_some(path)
}

#[cfg(unix)]
fn is_own_file(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: it cannot fail
    let user = unsafe { libc::geteuid() };
    // not that of a link's target: the link can be changed
    path.symlink_metadata().is_ok_and(|meta| meta.is_file() && meta.uid() == user && meta.mode() & 0o022 == 0)
}

/// The folder for temporary files belongs to the user.
#[cfg(not(unix))]
fn is_own_file(path: &Path) -> bool {
    path.is_file()
}

/// A program of GStreamer, with the folder it is in unless that is the system's.
pub fn program(name: &str, config: &Config) -> Option<(PathBuf, Option<PathBuf>)> {
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let of_folder = folders(&config.gst_path).into_iter().find_map(|folder| {
        let path = folder.join("bin").join(&name);
        path.is_file().then_some((path, Some(folder)))
    });
    of_folder.or_else(|| {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(OsStr::new(&path)).map(|dir| dir.join(&name)).find(|path| path.is_file()).map(|path| (path, None))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn versions() {
        let version = Version { major: 1, minor: 24, micro: 2, nano: 0 };
        assert_eq!((version.to_string(), version.as_config()), ("1.24.2".to_owned(), 1.24));
        assert_eq!(Version { nano: 1, ..version }.to_string(), "1.24.2.1");
        assert!(version.at_least(1, 24) && version.at_least(0, 99) && !version.at_least(1, 26) && !version.at_least(2, 0));
        for text in ["1.22", "1.28", "1.3", "2"] {
            let number: f64 = text.parse().unwrap();
            assert_eq!(Version::from_config(number).as_config(), number);
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_folder_of_the_user_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.to_str().unwrap();
        assert!(!folders(path).contains(&root.to_owned()), "there is no library in it");
        for folder in ["bin", "lib64/gstreamer-1.0", "libexec/gstreamer-1.0", "torrserver-plugins"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in ["lib64/libgstreamer-1.0.so.0", "libexec/gstreamer-1.0/gst-plugin-scanner", "bin/gst-discoverer-1.0"] {
            fs::write(root.join(file), "").unwrap();
        }
        assert_eq!(folders(path)[0], root);
        let config = Config { gst_path: path.to_owned(), ..Config::default() };
        assert_eq!(program("gst-discoverer-1.0", &config), Some((root.join("bin/gst-discoverer-1.0"), Some(root.to_owned()))));

        let variables = environment(Some(root), &[]);
        let get = |name: &str| variables.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_str().unwrap()).unwrap_or_default();
        assert_eq!(get("GST_PLUGIN_SYSTEM_PATH_1_0"), format!("{path}/lib64/gstreamer-1.0"));
        assert_eq!(get("GST_PLUGIN_SCANNER"), format!("{path}/libexec/gstreamer-1.0/gst-plugin-scanner"));
        assert!(get("PATH").starts_with(&format!("{path}/bin:")) && get(LIBRARY_PATH).starts_with(&format!("{path}/lib64")));
        assert!(get("GST_PLUGIN_PATH").starts_with(&format!("{path}/torrserver-plugins")));

        // what the system has is found without help
        assert!(environment(Some(Path::new("/usr")), &[]).iter().all(|(name, _)| *name == "GST_PLUGIN_PATH"));
    }

    #[test]
    #[cfg(unix)]
    fn a_registry_of_somebody_else_is_not_used() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let (own, link) = (dir.path().join("own"), dir.path().join("link"));
        fs::write(&own, "").unwrap();
        fs::set_permissions(&own, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(is_own_file(&own));
        symlink(&own, &link).unwrap();
        assert!(!is_own_file(&link) && !is_own_file(&dir.path().join("absent")));
        fs::set_permissions(&own, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(!is_own_file(&own), "everybody can write to it");
    }
}
