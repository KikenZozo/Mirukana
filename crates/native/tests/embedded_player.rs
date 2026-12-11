//! The whole path of the embedded player except Tauri: real libmpv decodes an **HEVC 10-bit** clip (black in the webview), renders it
//! to memory, the frame server turns it into JPEG, and a client reads it over HTTP like the page's `<img>` does.
//! Skipped (loudly) when libmpv is not installed.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use immersion_mpv::{Mpv, Options};
use immersion_native::frames::FrameServer;

fn clip() -> String {
    concat!(env!("CARGO_MANIFEST_DIR"), "/../immersion-mpv/tests/fixtures/hevc10.mkv").to_string()
}

fn read_part(s: &mut TcpStream, buf: &mut Vec<u8>) -> Vec<u8> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..i]).to_string();
            match head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).and_then(|n| n.trim().parse::<usize>().ok()) {
                Some(len) if buf.len() >= i + 4 + len => {
                    let jpeg = buf[i + 4..i + 4 + len].to_vec();
                    buf.drain(..i + 4 + len);
                    return jpeg;
                }
                Some(_) => {}
                None => {
                    buf.drain(..i + 4);
                    continue;
                }
            }
        }
        assert!(Instant::now() < end, "no picture within 10 s");
        let mut chunk = [0u8; 65536];
        let n = s.read(&mut chunk).expect("read");
        assert!(n > 0, "the server closed the connection");
        buf.extend_from_slice(&chunk[..n]);
    }
}

#[test]
fn an_hevc_10_bit_video_reaches_the_page_as_jpeg_pictures() {
    if let Err(e) = Mpv::available() {
        eprintln!("SKIPPED: {e}");
        return;
    }
    let mpv = Arc::new(Mpv::start(&Options { embedded: true, extra: vec![("ao".into(), "null".into())], ..Default::default() }, |_| {}).expect("start"));
    let again = Arc::downgrade(&mpv);
    let server = Arc::new(
        FrameServer::start(move || {
            if let Some(m) = again.upgrade() {
                m.resend();
            }
        })
        .unwrap(),
    );
    let push = server.clone();
    if mpv.start_frames(640, 360, move |f| push.push(f.width, f.height, f.rgb0)).is_err() {
        eprintln!("SKIPPED: this libmpv has no software renderer");
        return;
    }
    mpv.command(&["loadfile", &clip()]).unwrap();

    let url = server.url();
    let rest = url.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut s = TcpStream::connect(host).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(s, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
    let mut buf = Vec::new();
    // pictures arrive in order: possibly some black ones mpv draws before the file is open, then the video itself, which stays bright
    let mut means = Vec::new();
    for _ in 0..40 {
        let jpeg = read_part(&mut s, &mut buf);
        let mut d = jpeg_decoder::Decoder::new(&jpeg[..]);
        let px = d.decode().expect("a valid JPEG");
        let info = d.info().unwrap();
        assert_eq!((info.width, info.height), (640, 360));
        means.push(px.iter().map(|&b| b as f64).sum::<f64>() / px.len() as f64);
        if means.iter().filter(|m| **m > 20.0).count() >= 5 {
            break;
        }
    }
    let first = means.iter().position(|m| *m > 20.0).unwrap_or_else(|| panic!("the video never appeared: {means:?}"));
    assert!(means[first..].iter().all(|m| *m > 20.0), "once the video shows, it stays: {means:?}");
    assert!(means.len() - first >= 5, "several real pictures: {means:?}");
    mpv.close();
    server.stop();
}
