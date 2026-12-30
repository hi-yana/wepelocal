use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;

const WAIT: Duration = Duration::from_secs(2);
const SHORT: Duration = Duration::from_millis(50);
static NEXT_NAME: AtomicU64 = AtomicU64::new(0);

pub(super) fn test_name() -> PipeName {
    let mut namespace = [0; 32];
    namespace[..4].copy_from_slice(&std::process::id().to_le_bytes());
    namespace[4..12].copy_from_slice(&NEXT_NAME.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    PipeName::for_root(namespace)
}

#[test]
fn round_trip_preserves_message_boundaries() {
    let name = test_name();
    let mut listener = Listener::bind(&name).unwrap();
    let mut client = Connection::connect(&name, WAIT).unwrap();
    let mut server = listener.accept(WAIT).unwrap();
    let limit = vec![42; MAX_FRAME_BYTES];
    client.write_frame(&limit, WAIT).unwrap();
    assert_eq!(server.read_frame(WAIT).unwrap(), limit);
    client.write_frame(b"one", WAIT).unwrap();
    client.write_frame(b"two", WAIT).unwrap();
    assert_eq!(server.read_frame(WAIT).unwrap(), b"one");
    assert_eq!(server.read_frame(WAIT).unwrap(), b"two");
    server.write_frame(b"reply", WAIT).unwrap();
    assert_eq!(client.read_frame(WAIT).unwrap(), b"reply");
    drop(client);
    assert_eq!(server.read_frame(WAIT), Err(Error::PeerClosed));
}

#[test]
fn exclusive_first_instance_and_distinct_roots() {
    let name = test_name();
    let other = test_name();
    let mut listener = Listener::bind(&name).unwrap();
    assert!(matches!(
        Listener::bind(&name),
        Err(Error::Windows {
            operation: "CreateNamedPipeW",
            code: ERROR_ACCESS_DENIED
        })
    ));
    let mut other_listener = Listener::bind(&other).unwrap();
    let _client = Connection::connect(&name, WAIT).unwrap();
    assert!(matches!(
        Connection::connect(&name, SHORT),
        Err(Error::TimedOut)
    ));
    assert!(matches!(other_listener.accept(SHORT), Err(Error::TimedOut)));
    let _session = listener.accept(WAIT).unwrap();
}

#[test]
fn timeouts_recover_listener_but_retire_connection() {
    let name = test_name();
    assert!(matches!(
        Connection::connect(&name, SHORT),
        Err(Error::TimedOut)
    ));
    let mut listener = Listener::bind(&name).unwrap();
    assert!(matches!(listener.accept(SHORT), Err(Error::TimedOut)));
    thread::scope(|scope| {
        let client = scope.spawn(|| Connection::connect(&name, WAIT).unwrap());
        let mut server = listener.accept(WAIT).unwrap();
        let _client = client.join().unwrap();
        assert_eq!(server.read_frame(SHORT), Err(Error::TimedOut));
        assert_eq!(server.read_frame(WAIT), Err(Error::Closed));
    });
    round_trip_after_rearm(&mut listener, &name);
}

#[test]
fn validates_send_arguments_without_touching_pipe() {
    let name = test_name();
    let _listener = Listener::bind(&name).unwrap();
    let mut client = Connection::connect(&name, WAIT).unwrap();
    assert_eq!(client.write_frame(b"", WAIT), Err(Error::EmptyFrame));
    assert_eq!(
        client.write_frame(&vec![0; MAX_FRAME_BYTES + 1], WAIT),
        Err(Error::FrameTooLarge)
    );
    assert_eq!(
        client.read_frame(Duration::ZERO),
        Err(Error::InvalidTimeout)
    );
    assert_eq!(
        client.write_frame(b"data", MAX_TIMEOUT + SHORT),
        Err(Error::InvalidTimeout)
    );
    client.write_frame(b"ok", WAIT).unwrap();
}

#[test]
fn rejects_oversized_wire_message_and_drops_its_remainder() {
    let name = test_name();
    let mut listener = Listener::bind(&name).unwrap();
    thread::scope(|scope| {
        let client = scope.spawn(|| {
            let client = Connection::connect(&name, WAIT).unwrap();
            let raw = client.raw().unwrap();
            let payload = vec![1; READ_CAP as usize + 1];
            // SAFETY: A bounded test-only write bypasses the outgoing size check.
            // The payload is live until the overlapped write is retired.
            unsafe {
                overlapped(raw, timeout_ms(WAIT).unwrap(), "WriteFile", false, |op| {
                    WriteFile(raw, payload.as_ptr(), payload.len() as u32, null_mut(), op)
                })
            }
        });
        let mut server = listener.accept(WAIT).unwrap();
        assert_eq!(server.read_frame(WAIT), Err(Error::FrameTooLarge));
        assert_eq!(server.read_frame(WAIT), Err(Error::Closed));
        drop(server);
        assert!(matches!(
            client.join().unwrap(),
            Ok(_) | Err(Error::PeerClosed)
        ));
    });
    round_trip_after_rearm(&mut listener, &name);
}

fn round_trip_after_rearm(listener: &mut Listener, name: &PipeName) {
    thread::scope(|scope| {
        let client = scope.spawn(|| {
            let mut client = Connection::connect(name, WAIT).unwrap();
            client.write_frame(b"next", WAIT).unwrap();
            assert_eq!(client.read_frame(WAIT).unwrap(), b"ok");
        });
        let mut server = listener.accept(WAIT).unwrap();
        assert_eq!(server.read_frame(WAIT).unwrap(), b"next");
        server.write_frame(b"ok", WAIT).unwrap();
        client.join().unwrap();
    });
}
