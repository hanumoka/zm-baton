//! The channel end to end on this OS: bind, connect, exchange frames, refuse a second core.

use futures_util::{SinkExt, StreamExt};
use timo_ipc::{
    BindError, ConnectError, Control, Endpoint, Frame, FrameCodec, Listener, PROTOCOL_VERSION,
    connect,
};
use tokio_util::codec::Framed;

fn endpoint(name: &str) -> Endpoint {
    Endpoint::for_test(&format!("{name}-{}", std::process::id())).unwrap()
}

/// Unix: removes the socket and lock files a test core leaves, as a core that ends does.
/// Windows: a pipe goes away with its last handle.
fn remove_files(endpoint: &Endpoint) {
    if cfg!(unix) {
        let socket = std::path::PathBuf::from(endpoint.describe());
        let _ = std::fs::remove_file(socket.with_extension("lock"));
        let _ = std::fs::remove_file(socket);
    }
}

#[tokio::test]
async fn a_client_and_the_core_exchange_frames() {
    let endpoint = endpoint("exchange");
    let mut listener = Listener::bind(&endpoint).await.unwrap();

    let server = tokio::spawn(async move {
        let conn = listener.accept().await.unwrap();
        let mut framed = Framed::new(conn, FrameCodec::new());
        let hello = framed.next().await.unwrap().unwrap();
        assert!(matches!(
            hello,
            Frame::Control(Control::Hello {
                protocol: PROTOCOL_VERSION,
                ..
            })
        ));
        framed
            .send(Frame::Control(Control::Welcome {
                protocol: PROTOCOL_VERSION,
                core_pid: 1,
            }))
            .await
            .unwrap();
        framed
            .send(Frame::Output("안녕".as_bytes().to_vec().into()))
            .await
            .unwrap();
    });

    let conn = connect(&endpoint).await.unwrap();
    let mut framed = Framed::new(conn, FrameCodec::new());
    framed
        .send(Frame::Control(Control::Hello {
            protocol: PROTOCOL_VERSION,
            client: "test".into(),
        }))
        .await
        .unwrap();
    assert!(matches!(
        framed.next().await.unwrap().unwrap(),
        Frame::Control(Control::Welcome { .. })
    ));
    assert_eq!(
        framed.next().await.unwrap().unwrap(),
        Frame::Output("안녕".as_bytes().to_vec().into())
    );
    server.await.unwrap();
    remove_files(&endpoint);
}

#[tokio::test]
async fn a_second_core_for_the_same_endpoint_is_refused() {
    let endpoint = endpoint("second");
    let first = Listener::bind(&endpoint).await.unwrap();
    // Unix: the first core's lock refuses the second. Windows: the second opens the first's
    // pipe as a client to find out who holds the name; no accept is needed for that.
    let second = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        Listener::bind(&endpoint),
    )
    .await
    .expect("the second bind must not wait");
    match second {
        Err(BindError::AlreadyRunning) => {}
        Err(e) => panic!("expected AlreadyRunning, got {e}"),
        Ok(_) => panic!("expected AlreadyRunning, got a second listener"),
    }
    drop(first);
    remove_files(&endpoint);
}

#[tokio::test]
async fn connecting_with_no_core_says_not_running() {
    match connect(&endpoint("nobody")).await {
        Err(ConnectError::NotRunning) => {}
        Err(e) => panic!("expected NotRunning, got {e}"),
        Ok(_) => panic!("expected NotRunning, got a connection"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_stale_socket_file_is_replaced() {
    let endpoint = endpoint("stale");
    let path = std::path::PathBuf::from(endpoint.describe());
    {
        let _listener = Listener::bind(&endpoint).await.unwrap();
        // Dropping a tokio UnixListener leaves the file behind, like a core that crashed.
    }
    assert!(path.exists());
    let listener = Listener::bind(&endpoint).await.unwrap();
    drop(listener);
    remove_files(&endpoint);
}
