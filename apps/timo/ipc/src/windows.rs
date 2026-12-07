//! Windows: a named pipe that only this user's SID may open, one for each Windows session.
//!
//! A named pipe without an explicit access list can be opened by other users, so the core
//! creates every pipe instance with a protected access list that allows only this user
//! (SDDL `D:P(A;;GA;;;<SID>)`). The first instance is created with FILE_FLAG_FIRST_PIPE_INSTANCE,
//! so a second core, or another user who created the name first, makes the bind fail instead
//! of sharing the name. A client checks that the process behind the pipe runs as this user,
//! in this Windows session.
//!
//! The pipe's name holds the Windows session (`TokenSessionId`), as Timo's one window per
//! session does (the single-instance plugin's mutex is a name of the session). Where one user
//! may be signed in twice at once (Remote Desktop on Windows Server), each session has its own
//! core and terminal, so quitting in one session closes the only window attached to it
//! (round 10 of the PR #64 review, finding 128).
//!
//! Earlier builds of Timo named the pipe for the user alone (`timo-core-<SID>`). A core of such
//! a build may still run, and a window of this build would not find it under the new name. So
//! a window looks under the earlier names too (`earlier_core`) before it says that no core
//! runs or starts one (round 11, finding 139). It only opens that pipe and checks who serves
//! it; it sends nothing.

use std::io;
use std::os::windows::io::AsRawHandle;
use std::ptr;
use std::time::{Duration, Instant};

use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_PIPE_BUSY, GetLastError, HANDLE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER, TokenSessionId, TokenUser,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::endpoint::{BindError, BoxConn, ClaimError, ConnectError, Earlier};

/// The TOKEN_USER of a process, kept in a buffer aligned for the struct.
struct TokenUserBuf {
    buf: Vec<u64>,
}

impl TokenUserBuf {
    fn sid(&self) -> PSID {
        // SAFETY: `buf` holds a TOKEN_USER written by GetTokenInformation and outlives the pointer use.
        unsafe { (*(self.buf.as_ptr() as *const TOKEN_USER)).User.Sid }
    }
}

/// Who runs a process: its user, and the Windows session it belongs to.
struct Runner {
    user: TokenUserBuf,
    session: u32,
}

fn runner_of(process: HANDLE) -> io::Result<Runner> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: `process` is a process handle with query access; `token` receives a new handle.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let read = || -> io::Result<Runner> {
        let mut len = 0u32;
        // SAFETY: a size query with no buffer; it fails and sets `len`.
        unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut len) };
        if len == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: `buf` has at least `len` bytes.
        if unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut session = 0u32;
        // SAFETY: TokenSessionId writes one u32 into `session`.
        if unsafe {
            GetTokenInformation(
                token,
                TokenSessionId,
                (&raw mut session).cast(),
                size_of::<u32>() as u32,
                &mut len,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Runner {
            user: TokenUserBuf { buf },
            session,
        })
    };
    let result = read();
    // SAFETY: `token` was opened above and is closed once.
    unsafe { CloseHandle(token) };
    result
}

fn current() -> io::Result<Runner> {
    // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing.
    runner_of(unsafe { GetCurrentProcess() })
}

fn sid_string(sid: PSID) -> io::Result<String> {
    let mut wide: *mut u16 = ptr::null_mut();
    // SAFETY: `sid` is a valid SID; `wide` receives a LocalAlloc'd string.
    if unsafe { ConvertSidToStringSidW(sid, &mut wide) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the string is NUL-terminated and freed once after copying.
    let text = unsafe {
        let len = (0..).take_while(|&i| *wide.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(wide, len));
        LocalFree(wide.cast());
        text
    };
    Ok(text)
}

#[derive(Debug, Clone)]
pub struct Endpoint {
    name: String,
    sid: String,
    /// The names earlier builds gave the same core.
    earlier: Vec<String>,
}

impl Endpoint {
    pub fn new(test_name: Option<&str>) -> io::Result<Self> {
        let me = current()?;
        let sid = sid_string(me.user.sid())?;
        let session = me.session;
        let (name, earlier) = match test_name {
            None => (
                format!(r"\\.\pipe\timo-core-{sid}-{session}"),
                format!(r"\\.\pipe\timo-core-{sid}"),
            ),
            Some(test) => (
                format!(r"\\.\pipe\timo-test-{test}-{sid}-{session}"),
                format!(r"\\.\pipe\timo-test-{test}-{sid}"),
            ),
        };
        Ok(Self {
            name,
            sid,
            earlier: vec![earlier],
        })
    }

    pub fn describe(&self) -> String {
        self.name.clone()
    }
}

/// A named mutex that one Timo window process of this user holds in this Windows session
/// (`Local\timo-window-<SID>`), for as long as it runs.
pub struct WindowGuard(HANDLE);

// SAFETY: a mutex handle may be held and closed from any thread.
unsafe impl Send for WindowGuard {}
unsafe impl Sync for WindowGuard {}

impl Drop for WindowGuard {
    fn drop(&mut self) {
        // SAFETY: created by CreateMutexW, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Takes this session's window mutex: the window process's own check that it is the only one,
/// besides the single-instance plugin's (round 11 of the PR #64 review, finding 141).
pub fn claim_window(test_name: Option<&str>) -> Result<WindowGuard, ClaimError> {
    let me = current()?;
    let sid = sid_string(me.user.sid())?;
    let name = match test_name {
        None => format!(r"Local\timo-window-{sid}"),
        Some(test) => format!(r"Local\timo-test-window-{test}-{sid}"),
    };
    claim_with(&name, |name| {
        // SAFETY: `name` is NUL-terminated; no security attributes, not owned at creation.
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        // SAFETY: read right after the call it describes.
        (handle, unsafe { GetLastError() })
    })
}

/// `create` makes the mutex `name` (NUL-terminated) and returns its handle, null on failure,
/// and the error Windows set. A mutex that existed already is another window's: its handle is
/// closed. One that could not be made is a failure: the plugin would go on as the first
/// window then, and this process must not.
fn claim_with(
    name: &str,
    create: impl FnOnce(&[u16]) -> (HANDLE, u32),
) -> Result<WindowGuard, ClaimError> {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let (handle, error) = create(&wide);
    if handle.is_null() {
        return Err(ClaimError::Failed(io::Error::from_raw_os_error(
            error as i32,
        )));
    }
    if error == ERROR_ALREADY_EXISTS {
        // SAFETY: a handle CreateMutexW returned, closed once.
        unsafe { CloseHandle(handle) };
        return Err(ClaimError::Taken);
    }
    Ok(WindowGuard(handle))
}

/// A security descriptor whose access list allows only one user.
struct PipeSecurity {
    descriptor: PSECURITY_DESCRIPTOR,
}

// SAFETY: the descriptor is a private heap allocation that nothing else refers to.
unsafe impl Send for PipeSecurity {}
unsafe impl Sync for PipeSecurity {}

impl PipeSecurity {
    fn only_user(sid: &str) -> io::Result<Self> {
        // D: access list, P: protected (nothing inherited), one entry: allow everything to this SID.
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: `sddl` is NUL-terminated; `descriptor` receives a LocalAlloc'd descriptor.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { descriptor })
    }

    fn create(&self, name: &str, first: bool) -> io::Result<NamedPipeServer> {
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor,
            bInheritHandle: 0,
        };
        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(first)
            .reject_remote_clients(true);
        // SAFETY: `attrs` and the descriptor it points to are valid for the duration of the call.
        unsafe {
            options.create_with_security_attributes_raw(
                name,
                (&mut attrs as *mut SECURITY_ATTRIBUTES).cast(),
            )
        }
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW, freed once.
        unsafe { LocalFree(self.descriptor) };
    }
}

pub struct Listener {
    name: String,
    security: PipeSecurity,
    next: NamedPipeServer,
}

impl Listener {
    pub async fn bind(endpoint: &Endpoint) -> Result<Self, BindError> {
        let security = PipeSecurity::only_user(&endpoint.sid)?;
        match security.create(&endpoint.name, true) {
            Ok(next) => Ok(Self {
                name: endpoint.name.clone(),
                security,
                next,
            }),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                // The name exists already. Ours, or another user's? Ask as a client would.
                match connect(endpoint).await {
                    Ok(_) => Err(BindError::AlreadyRunning),
                    Err(ConnectError::NotThisUser(why)) => Err(BindError::NotPrivate(why)),
                    Err(ConnectError::NotRunning) => Err(BindError::Io(e)),
                    Err(ConnectError::Io(e)) => Err(BindError::Io(e)),
                }
            }
            Err(e) => Err(e.into()),
        }
    }

    pub async fn accept(&mut self) -> io::Result<BoxConn> {
        self.next.connect().await?;
        // Create the next instance before handing this one out, so clients never find no pipe.
        let next = self.security.create(&self.name, false)?;
        Ok(Box::new(std::mem::replace(&mut self.next, next)))
    }
}

pub async fn connect(endpoint: &Endpoint) -> Result<(BoxConn, Option<u32>), ConnectError> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let client = loop {
        match ClientOptions::new().open(&endpoint.name) {
            Ok(client) => break client,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ConnectError::NotRunning),
            Err(e)
                if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                    && Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                return Err(ConnectError::NotThisUser(format!(
                    "{} does not let this user in",
                    endpoint.name
                )));
            }
            Err(e) => return Err(e.into()),
        }
    };
    let pid = check_server_is_this_user(client.as_raw_handle())?;
    Ok((Box::new(client), Some(pid)))
}

/// Looks for a core of an earlier build under the names it used (`Endpoint::earlier`): a pipe
/// served by this user in this Windows session. Another user's pipe, or one served from
/// another session, is not this session's core and is passed over. Sends nothing on the pipe.
pub async fn earlier_core(endpoint: &Endpoint) -> Earlier {
    earlier_core_with(&endpoint.earlier, |name| ClientOptions::new().open(name)).await
}

/// `earlier_core`, opening each name with `open`. A pipe that would not open says nothing of
/// who serves it: only one that does not exist is passed over. Windows refuses to open a pipe
/// for another user, and also for this user when an elevated process serves it (round 12 of
/// the PR #64 review, finding 148).
async fn earlier_core_with(
    names: &[String],
    mut open: impl FnMut(&str) -> io::Result<NamedPipeClient>,
) -> Earlier {
    for name in names {
        let deadline = Instant::now() + Duration::from_secs(2);
        let client = loop {
            match open(name) {
                Ok(client) => break Some(client),
                Err(e) if e.kind() == io::ErrorKind::NotFound => break None,
                Err(e)
                    if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                        && Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(e) => return Earlier::Unknown(format!("{name}: {e}")),
            }
        };
        let Some(client) = client else { continue };
        match server_of(client.as_raw_handle()) {
            Ok(Server::Mine(pid)) => return Earlier::Running { pid },
            Ok(Server::Other(_)) => {}
            Err(e) => return Earlier::Unknown(format!("{name}: {e}")),
        }
    }
    Earlier::NotRunning
}

/// Who serves a pipe.
enum Server {
    /// This user, in this Windows session: the process id.
    Mine(u32),
    /// Another user, or another session: why.
    Other(String),
}

/// Refuses a pipe whose server process does not run as this user, in this Windows session.
/// Returns that process id.
fn check_server_is_this_user(pipe: HANDLE) -> Result<u32, ConnectError> {
    match server_of(pipe)? {
        Server::Mine(pid) => Ok(pid),
        Server::Other(why) => Err(ConnectError::NotThisUser(why)),
    }
}

/// Who serves the pipe `pipe` is connected to. Err if that could not be found out.
fn server_of(pipe: HANDLE) -> Result<Server, ConnectError> {
    let mut pid = 0u32;
    // SAFETY: `pipe` is a connected client handle.
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: plain query; a null handle means failure.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(ConnectError::NotThisUser(format!(
            "cannot inspect process {pid} behind the pipe: {}",
            io::Error::last_os_error()
        )));
    }
    let server = runner_of(process);
    // SAFETY: opened above, closed once.
    unsafe { CloseHandle(process) };
    let server = server.map_err(|e| {
        ConnectError::NotThisUser(format!("cannot read who runs process {pid}: {e}"))
    })?;
    let me = current()?;
    // SAFETY: both SIDs point into live TOKEN_USER buffers.
    if unsafe { EqualSid(server.user.sid(), me.user.sid()) } == 0 {
        return Ok(Server::Other(format!(
            "process {pid} behind the pipe runs as another user"
        )));
    }
    if server.session != me.session {
        return Ok(Server::Other(format!(
            "process {pid} behind the pipe runs in Windows session {}, not in this one ({})",
            server.session, me.session
        )));
    }
    Ok(Server::Mine(pid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::Endpoint as PublicEndpoint;
    use crate::endpoint::Listener as PublicListener;
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertStringSidToSidW,
        GetSecurityInfo, SE_KERNEL_OBJECT,
    };
    use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;

    /// The access list Windows stored on a pipe, as SDDL.
    fn dacl_of(handle: HANDLE) -> String {
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: `handle` was opened with read access, which includes READ_CONTROL.
        let status = unsafe {
            GetSecurityInfo(
                handle,
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(status, 0, "GetSecurityInfo failed");
        let mut wide: *mut u16 = ptr::null_mut();
        // SAFETY: valid descriptor from GetSecurityInfo.
        let ok = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut wide,
                ptr::null_mut(),
            )
        };
        assert_ne!(
            ok, 0,
            "ConvertSecurityDescriptorToStringSecurityDescriptorW failed"
        );
        // SAFETY: NUL-terminated strings from the calls above, each freed once.
        unsafe {
            let len = (0..).take_while(|&i| *wide.add(i) != 0).count();
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(wide, len));
            LocalFree(wide.cast());
            LocalFree(descriptor);
            text
        }
    }

    /// Whether the SID written as `text` in SDDL, as a number or as an alias such as `LA`,
    /// is this user's. Windows writes a well-known account by its alias.
    fn is_this_user(text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let mut sid: PSID = ptr::null_mut();
        // SAFETY: a NUL-terminated string; `sid` receives a SID allocated by Windows.
        if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 {
            return false;
        }
        let me = current().unwrap();
        // SAFETY: both point to valid SIDs.
        let same = unsafe { EqualSid(sid, me.user.sid()) } != 0;
        // SAFETY: allocated by ConvertStringSidToSidW, freed once.
        unsafe { LocalFree(sid) };
        same
    }

    /// The core's pipe is this user's in this Windows session: a second sign-in of the same
    /// user has a pipe, a core and a terminal of its own (round 10, finding 128).
    #[test]
    fn the_pipe_is_named_for_this_user_and_this_windows_session() {
        let me = current().unwrap();
        let sid = sid_string(me.user.sid()).unwrap();
        let endpoint = Endpoint::new(None).unwrap();
        assert_eq!(
            endpoint.name,
            format!(r"\\.\pipe\timo-core-{sid}-{}", me.session)
        );
        assert_eq!(endpoint.earlier, [format!(r"\\.\pipe\timo-core-{sid}")]);
    }

    /// One window process holds the session's window mutex: a second one is refused, and so
    /// is one whose mutex Windows could not make (round 11, finding 141).
    #[test]
    fn only_one_window_process_holds_the_window_mutex() {
        let name = format!("claim-{}", std::process::id());
        let first = claim_window(Some(&name)).unwrap();
        assert!(matches!(claim_window(Some(&name)), Err(ClaimError::Taken)));
        drop(first);
        let again = claim_window(Some(&name)).unwrap();
        drop(again);
        let denied = claim_with("any", |_| (ptr::null_mut(), 5));
        assert!(
            matches!(&denied, Err(ClaimError::Failed(e)) if e.raw_os_error() == Some(5)),
            "{:?}",
            denied.err()
        );
    }

    /// A pipe under an earlier name that Windows will not open is not taken for none: who
    /// serves it is not known (round 12 of the PR #64 review, finding 148).
    #[tokio::test]
    async fn an_earlier_pipe_that_will_not_open_is_not_known() {
        let names = vec![r"\\.\pipe\timo-test-not-opened".to_owned()];
        let denied = earlier_core_with(&names, |_| Err(io::Error::from_raw_os_error(5))).await;
        assert!(matches!(denied, Earlier::Unknown(_)), "{denied:?}");
        let none = earlier_core_with(&names, |_| Err(io::Error::from_raw_os_error(2))).await;
        assert_eq!(none, Earlier::NotRunning);
    }

    /// A core of an earlier build, under the name it used, is found and named by its process;
    /// with none there, none is found (round 11, finding 139). Nothing is sent to it.
    #[tokio::test]
    async fn a_core_under_an_earlier_name_is_found_without_being_asked_anything() {
        let endpoint =
            PublicEndpoint::for_test(&format!("earlier-{}", std::process::id())).unwrap();
        assert_eq!(earlier_core(&endpoint.inner).await, Earlier::NotRunning);
        let security = PipeSecurity::only_user(&endpoint.inner.sid).unwrap();
        let mut earlier = security.create(&endpoint.inner.earlier[0], true).unwrap();
        assert_eq!(
            earlier_core(&endpoint.inner).await,
            Earlier::Running {
                pid: std::process::id()
            }
        );
        // What the earlier core got: a connection, and nothing on it.
        earlier.connect().await.unwrap();
        let mut got = [0u8; 1];
        let read = tokio::time::timeout(
            Duration::from_millis(200),
            tokio::io::AsyncReadExt::read(&mut earlier, &mut got),
        )
        .await;
        assert!(
            matches!(read, Err(_) | Ok(Ok(0)) | Ok(Err(_))),
            "the earlier core was sent something: {read:?}"
        );
    }

    #[test]
    fn a_sid_is_compared_by_value_not_by_how_it_is_written() {
        let endpoint = PublicEndpoint::for_test("sid").unwrap();
        assert!(is_this_user(&endpoint.inner.sid));
        assert!(!is_this_user("WD"), "Everyone");
        assert!(!is_this_user("not a sid"));
    }

    #[tokio::test]
    async fn the_pipe_lets_in_only_this_user() {
        let endpoint = PublicEndpoint::for_test(&format!("dacl-{}", std::process::id())).unwrap();
        let mut listener = PublicListener::bind(&endpoint).await.unwrap();
        let accept = tokio::spawn(async move { listener.accept().await.map(|_| ()) });

        let client = ClientOptions::new().open(&endpoint.inner.name).unwrap();
        let sddl = dacl_of(client.as_raw_handle());
        assert!(
            sddl.starts_with("D:P("),
            "the access list must be protected: {sddl}"
        );
        // Each entry is (type;flags;rights;object type;inherited object type;SID).
        let entries: Vec<&str> = sddl["D:P".len()..]
            .split(['(', ')'])
            .filter(|entry| !entry.is_empty())
            .collect();
        assert_eq!(entries.len(), 1, "exactly one entry: {sddl}");
        let fields: Vec<&str> = entries[0].split(';').collect();
        assert_eq!(fields.len(), 6, "one well-formed entry: {sddl}");
        assert_eq!(fields[0], "A", "an allow entry: {sddl}");
        assert!(
            matches!(fields[2], "FA" | "GA"),
            "all access to the pipe: {sddl}"
        );
        assert!(
            is_this_user(fields[5]),
            "the entry must name this user: {sddl}"
        );

        check_server_is_this_user(client.as_raw_handle()).unwrap();
        drop(client);
        accept.await.unwrap().unwrap();
    }
}
