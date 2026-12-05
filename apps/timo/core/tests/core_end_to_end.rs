//! The core end to end, with this OS's real default shell, over the real channel:
//! attach and see output, find a running program, attach again and see the screen,
//! then shut down and check the program is gone (zm-docs DEC-0289 2, DEC-0290 1·2).

use std::num::NonZeroU16;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use timo_core::{default_shell, serve};
use timo_ipc::{
    BoxConn, ConnectError, Control, Endpoint, Frame, FrameCodec, PROTOCOL_VERSION, ProgramInfo,
    connect,
};
use tokio::time::timeout;
use tokio_util::codec::Framed;

type Conn = Framed<BoxConn, FrameCodec>;

const ROWS: u16 = 30;
const COLS: u16 = 100;
const WAIT: Duration = Duration::from_secs(30);

#[cfg(windows)]
const LONG_COMMAND: &str = "ping -n 120 127.0.0.1\r";
#[cfg(windows)]
const LONG_PROGRAM: &str = "ping";
#[cfg(unix)]
const LONG_COMMAND: &str = "sleep 120\r";
#[cfg(unix)]
const LONG_PROGRAM: &str = "sleep";

async fn open(endpoint: &Endpoint) -> Conn {
    let deadline = Instant::now() + WAIT;
    let conn = loop {
        match connect(endpoint).await {
            Ok(conn) => break conn,
            Err(ConnectError::NotRunning) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => panic!("cannot connect: {e}"),
        }
    };
    let mut conn = Framed::new(conn, FrameCodec::new());
    conn.send(Frame::Control(Control::Hello {
        protocol: PROTOCOL_VERSION,
        client: "test".into(),
    }))
    .await
    .unwrap();
    match conn.next().await {
        Some(Ok(Frame::Control(Control::Welcome { .. }))) => conn,
        other => panic!("expected Welcome, got {other:?}"),
    }
}

/// A client-side screen, to read what the core sent.
struct Screen {
    parser: vt100::Parser,
}

impl Screen {
    fn new() -> Self {
        Self {
            parser: vt100::Parser::new(
                NonZeroU16::new(ROWS).unwrap(),
                NonZeroU16::new(COLS).unwrap(),
                2000,
            ),
        }
    }

    fn text(&self) -> String {
        self.parser.screen().contents()
    }
}

/// Reads output into `screen` until `done` says the text is there.
async fn read_until(conn: &mut Conn, screen: &mut Screen, done: impl Fn(&str) -> bool) {
    let result = timeout(WAIT, async {
        while !done(&screen.text()) {
            match conn.next().await {
                Some(Ok(Frame::Output(bytes))) => {
                    screen.parser.process(&bytes);
                    // Answer the cursor position query as a real terminal (xterm.js) would.
                    if bytes.windows(4).any(|w| w == b"[6n") {
                        let (row, col) = screen.parser.screen().cursor_position();
                        let reply = format!("[{};{}R", row + 1, col + 1);
                        conn.send(Frame::Input(reply.into_bytes().into()))
                            .await
                            .unwrap();
                    }
                }
                Some(Ok(_)) => {}
                other => panic!("connection ended: {other:?}"),
            }
        }
    })
    .await;
    assert!(result.is_ok(), "timed out; screen:\n{}", screen.text());
}

async fn attach(conn: &mut Conn) {
    conn.send(Frame::Control(Control::Attach {
        cols: COLS,
        rows: ROWS,
    }))
    .await
    .unwrap();
    loop {
        match conn.next().await {
            Some(Ok(Frame::Control(Control::Attached))) => return,
            Some(Ok(_)) => {}
            other => panic!("expected Attached, got {other:?}"),
        }
    }
}

async fn query_programs(endpoint: &Endpoint) -> timo_ipc::Programs {
    let mut conn = open(endpoint).await;
    conn.send(Frame::Control(Control::QueryPrograms))
        .await
        .unwrap();
    loop {
        match conn.next().await {
            Some(Ok(Frame::Control(Control::Programs(programs)))) => return programs,
            Some(Ok(_)) => {}
            other => panic!("expected Programs, got {other:?}"),
        }
    }
}

fn is_running(pid: u32) -> bool {
    let Ok(mut system) = sysinfo::System::new() else {
        return true;
    };
    let pid = sysinfo::Pid::from_u32(pid);
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    system.process(pid).is_some()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_terminal_survives_detach_and_ends_on_shutdown() {
    let endpoint = Endpoint::for_test(&format!("e2e-{}", std::process::id())).unwrap();
    let core = {
        let endpoint = endpoint.clone();
        tokio::spawn(async move { serve(&endpoint, default_shell()).await })
    };

    // 1. Attach and run a command.
    let mut first = open(&endpoint).await;
    attach(&mut first).await;
    let mut screen = Screen::new();
    first
        .send(Frame::Input("echo timo-marker-1\r".into()))
        .await
        .unwrap();
    read_until(&mut first, &mut screen, |text| {
        text.matches("timo-marker-1").count() >= 2
    })
    .await;

    // 2. Nothing but the shell is running.
    let idle = query_programs(&endpoint).await;
    assert!(idle.known, "the core should know: {idle:?}");
    assert!(
        !idle
            .programs
            .iter()
            .any(|p| p.name.to_lowercase().contains(LONG_PROGRAM)),
        "{idle:?}"
    );

    // 3. Start a long command and close the window's connection.
    first.send(Frame::Input(LONG_COMMAND.into())).await.unwrap();
    let deadline = Instant::now() + WAIT;
    let running = loop {
        let programs = query_programs(&endpoint).await;
        if let Some(program) = programs
            .programs
            .iter()
            .find(|p| p.name.to_lowercase().contains(LONG_PROGRAM))
        {
            break program.clone();
        }
        assert!(
            Instant::now() < deadline,
            "{LONG_PROGRAM} never showed up: {programs:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    drop(first);

    // 4. Attach again: the earlier output is on the redrawn screen, and the shell still runs.
    let mut second = open(&endpoint).await;
    attach(&mut second).await;
    let mut screen = Screen::new();
    read_until(&mut second, &mut screen, |text| {
        text.contains("timo-marker-1")
    })
    .await;
    assert!(
        is_running(running.pid),
        "{LONG_PROGRAM} should still run after the client left"
    );

    // 5. Shut down: the core reports the program, ends it and stops serving.
    second
        .send(Frame::Control(Control::Shutdown))
        .await
        .unwrap();
    let reported: Vec<ProgramInfo> = timeout(WAIT, async {
        loop {
            match second.next().await {
                Some(Ok(Frame::Control(Control::ShuttingDown { programs }))) => return programs,
                Some(Ok(_)) => {}
                other => panic!("expected ShuttingDown, got {other:?}"),
            }
        }
    })
    .await
    .expect("no ShuttingDown");
    assert!(
        reported.iter().any(|p| p.pid == running.pid),
        "{reported:?}"
    );
    timeout(WAIT, core)
        .await
        .expect("the core did not stop")
        .unwrap()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_running(running.pid) {
        assert!(
            Instant::now() < deadline,
            "{LONG_PROGRAM} is still running after shutdown"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
