//! The picture of the embedded player, from libmpv to the page.
//!
//! libmpv renders each video frame to memory; this turns it into a JPEG and serves the latest ones to the page as an endless
//! `multipart/x-mixed-replace` response (the format `<img>` understands natively). The page draws its own subtitles, dictionary card
//! and controls over that image, which is what makes the words clickable whatever the video codec is.
//!
//! The server listens on `127.0.0.1` only, on a random port, and answers only the URL that contains a random token: another program
//! or web page on the machine cannot guess it. It carries decoded pictures of the video the user chose to play, never the stream itself.

use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use rand::RngCore;

/// JPEG quality: anime is flat colours and hard edges, 80 keeps them clean at a few hundred KB per second.
const QUALITY: u8 = 80;
const MAX_CLIENTS: usize = 4;
const BOUNDARY: &str = "mirukanaframe";

struct Shared {
    /// (sequence number, latest picture)
    latest: Mutex<(u64, Option<Arc<Vec<u8>>>)>,
    cv: Condvar,
    clients: AtomicUsize,
    stop: AtomicBool,
}

pub struct FrameServer {
    port: u16,
    token: String,
    shared: Arc<Shared>,
}

/// RGBA/`rgb0` pixels → JPEG (the fourth byte of each pixel is ignored).
pub fn encode_jpeg(width: u32, height: u32, rgb0: &[u8]) -> Option<Vec<u8>> {
    let (w, h) = (u16::try_from(width).ok()?, u16::try_from(height).ok()?);
    if rgb0.len() != (width as usize) * (height as usize) * 4 {
        return None;
    }
    let mut out = Vec::with_capacity(rgb0.len() / 8);
    jpeg_encoder::Encoder::new(&mut out, QUALITY).encode(rgb0, w, h, jpeg_encoder::ColorType::Rgba).ok()?;
    Some(out)
}

impl FrameServer {
    /// Starts listening. `on_client` is called (from a connection thread) each time the page connects, so that the player can
    /// send the current picture again: a paused video produces no new frame by itself.
    pub fn start(on_client: impl Fn() + Send + Sync + 'static) -> std::io::Result<FrameServer> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let mut raw = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut raw);
        let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let shared = Arc::new(Shared { latest: Mutex::new((0, None)), cv: Condvar::new(), clients: AtomicUsize::new(0), stop: AtomicBool::new(false) });
        let on_client = Arc::new(on_client);
        {
            let (shared, token) = (shared.clone(), token.clone());
            std::thread::Builder::new().name("frame-server".into()).spawn(move || {
                for conn in listener.incoming() {
                    if shared.stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = conn else { continue };
                    let (shared, token, on_client) = (shared.clone(), token.clone(), on_client.clone());
                    let _ = std::thread::Builder::new().name("frame-client".into()).spawn(move || serve(stream, &shared, &token, &*on_client));
                }
            })?;
        }
        Ok(FrameServer { port, token, shared })
    }

    /// Address the page puts in an `<img src>`.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/frames/{}", self.port, self.token)
    }

    /// Is anybody looking? (Encoding is skipped when nobody is.)
    pub fn has_clients(&self) -> bool {
        self.shared.clients.load(Ordering::SeqCst) > 0
    }

    /// Publishes a rendered picture; connected pages get it right away. Encodes only when somebody is connected.
    pub fn push(&self, width: u32, height: u32, rgb0: &[u8]) {
        if !self.has_clients() {
            return;
        }
        if let Some(jpeg) = encode_jpeg(width, height, rgb0) {
            let mut g = self.shared.latest.lock().unwrap_or_else(|e| e.into_inner());
            *g = (g.0 + 1, Some(Arc::new(jpeg)));
            self.shared.cv.notify_all();
        }
    }

    /// Stops the server: open connections end, the port is released.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.cv.notify_all();
        let _ = TcpStream::connect(("127.0.0.1", self.port)); // wakes the accept loop
    }
}

impl Drop for FrameServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn serve(stream: TcpStream, shared: &Shared, token: &str, on_client: &(dyn Fn() + Send + Sync)) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut request = String::new();
    if reader.read_line(&mut request).is_err() {
        return;
    }
    // the headers are not needed: drain them so the client is not left waiting
    let mut line = String::new();
    while reader.read_line(&mut line).map(|n| n > 2).unwrap_or(false) {
        line.clear();
    }
    let mut out = stream;
    let path = request.split_whitespace().nth(1).unwrap_or("");
    let ok = request.starts_with("GET ") && path == format!("/frames/{token}");
    if !ok {
        let _ = out.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    if shared.clients.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
        shared.clients.fetch_sub(1, Ordering::SeqCst);
        let _ = out.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary={BOUNDARY}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n");
    let mut seen = 0u64;
    if out.write_all(head.as_bytes()).is_ok() {
        on_client();
        'frames: loop {
            let frame = {
                let mut g = shared.latest.lock().unwrap_or_else(|e| e.into_inner());
                while g.0 == seen && !shared.stop.load(Ordering::SeqCst) {
                    g = shared.cv.wait_timeout(g, Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner()).0;
                }
                if shared.stop.load(Ordering::SeqCst) {
                    break 'frames;
                }
                seen = g.0;
                g.1.clone()
            };
            let Some(jpeg) = frame else { continue };
            let part = format!("--{BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", jpeg.len());
            if out.write_all(part.as_bytes()).and_then(|_| out.write_all(&jpeg)).and_then(|_| out.write_all(b"\r\n")).is_err() {
                break; // the page went away
            }
        }
    }
    shared.clients.fetch_sub(1, Ordering::SeqCst);
    let _ = out.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::atomic::AtomicU32;

    /// A picture with a red/green/blue gradient so that a decoded JPEG can be recognised.
    fn gradient(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, 128, 0]);
            }
        }
        v
    }

    fn get(port: u16, path: &str) -> TcpStream {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        s
    }

    fn port_of(server: &FrameServer) -> u16 {
        server.url().split(':').nth(2).unwrap().split('/').next().unwrap().parse().unwrap()
    }

    /// Reads the next JPEG part of a multipart response.
    fn next_jpeg(s: &mut TcpStream, buf: &mut Vec<u8>) -> Vec<u8> {
        loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..i]).to_string();
                if let Some(len) = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).and_then(|n| n.trim().parse::<usize>().ok()) {
                    let start = i + 4;
                    if buf.len() >= start + len {
                        let jpeg = buf[start..start + len].to_vec();
                        buf.drain(..start + len);
                        return jpeg;
                    }
                } else {
                    buf.drain(..i + 4); // the response head: not a part yet
                    continue;
                }
            }
            let mut chunk = [0u8; 65536];
            let n = s.read(&mut chunk).expect("a frame arrives");
            assert!(n > 0, "the connection ended before a frame");
            buf.extend_from_slice(&chunk[..n]);
        }
    }

    #[test]
    fn a_picture_becomes_a_decodable_jpeg_of_the_same_size() {
        let jpeg = encode_jpeg(64, 48, &gradient(64, 48)).unwrap();
        assert_eq!(&jpeg[..2], &[0xff, 0xd8]);
        let mut d = jpeg_decoder::Decoder::new(&jpeg[..]);
        let px = d.decode().unwrap();
        let info = d.info().unwrap();
        assert_eq!((info.width, info.height), (64, 48));
        // top-left is dark red-ish, bottom-right bright: the gradient survives
        assert!(px[0] < 40 && px[px.len() - 3] > 200);
        assert!(encode_jpeg(64, 48, &[0; 10]).is_none(), "a wrong buffer size is refused");
    }

    #[test]
    fn the_page_receives_the_latest_picture_and_the_player_is_asked_to_resend_on_connect() {
        let asked = Arc::new(AtomicU32::new(0));
        let a = asked.clone();
        let server = FrameServer::start(move || {
            a.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        let port = port_of(&server);
        assert!(!server.has_clients());
        server.push(32, 32, &gradient(32, 32)); // nobody connected: nothing is encoded or kept
        let path = server.url().replacen(&format!("http://127.0.0.1:{port}"), "", 1);
        let mut s = get(port, &path);
        for _ in 0..100 {
            if asked.load(Ordering::SeqCst) > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(asked.load(Ordering::SeqCst), 1, "the player is asked for the current picture once");
        server.push(32, 32, &gradient(32, 32));
        let mut buf = Vec::new();
        let first = next_jpeg(&mut s, &mut buf);
        assert_eq!(&first[..2], &[0xff, 0xd8]);
        server.push(48, 16, &gradient(48, 16));
        let second = next_jpeg(&mut s, &mut buf);
        let mut d = jpeg_decoder::Decoder::new(&second[..]);
        d.decode().unwrap();
        assert_eq!((d.info().unwrap().width, d.info().unwrap().height), (48, 16), "a size change reaches the page");
    }

    #[test]
    fn only_the_secret_address_is_served() {
        let server = FrameServer::start(|| {}).unwrap();
        let port = port_of(&server);
        for path in ["/", "/frames/", "/frames/not-the-token", "/frames/../x"] {
            let mut s = get(port, path);
            let mut reply = String::new();
            let _ = s.read_to_string(&mut reply);
            assert!(reply.starts_with("HTTP/1.1 404"), "{path} must be refused, got {reply:?}");
        }
        assert!(!server.has_clients());
    }

    #[test]
    fn stopping_ends_the_connections_and_releases_the_port() {
        let server = FrameServer::start(|| {}).unwrap();
        let port = port_of(&server);
        let path = server.url().replacen(&format!("http://127.0.0.1:{port}"), "", 1);
        let mut s = get(port, &path);
        let mut head = [0u8; 12];
        s.read_exact(&mut head).unwrap();
        assert!(head.starts_with(b"HTTP/1.1 200"));
        server.stop();
        let mut rest = Vec::new();
        let _ = s.read_to_end(&mut rest); // ends: no hang
        drop(server);
        std::thread::sleep(Duration::from_millis(200));
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok(), "the port is free again");
    }
}
