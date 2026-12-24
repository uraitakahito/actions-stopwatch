//! 偽の GitHub。決めた順に答えるか、渡した関数で答え、届いた要求を控える。ほかの crate の試験も使う。

// 試験の file ごとに、使う口が違う。
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
    /// 本文の途中で切る。
    pub cut: bool,
}

impl Reply {
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            ..Self::default()
        }
    }

    pub fn header(mut self, name: &'static str, value: impl ToString) -> Self {
        self.headers.push((name, value.to_string()));
        self
    }

    pub fn cut(mut self) -> Self {
        self.cut = true;
        self
    }
}

pub struct Fake {
    pub base: String,
    replies: Arc<Mutex<VecDeque<Reply>>>,
    heard: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    /// 動いている tokio の runtime の中で呼ぶ。
    pub async fn start() -> Self {
        let replies: Arc<Mutex<VecDeque<Reply>>> = Arc::default();
        let queue = replies.clone();
        let fake = Self::answering(move |_| {
            // 決めていない要求には 500 を返し、試験を落とす。
            let reply = queue.lock().unwrap().pop_front();
            reply.unwrap_or_else(|| Reply::new(500, "決めていない要求"))
        })
        .await;
        Self { replies, ..fake }
    }

    /// 要求（1 行目と header と、あれば本文）を `answer` に渡して答える。
    pub async fn answering(answer: impl Fn(&str) -> Reply + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            replies: Arc::default(),
            heard: Arc::default(),
        };
        let heard = fake.heard.clone();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                // header の終わりまでと、content-length の分の本文まで読む。
                let mut want = None;
                loop {
                    if want.is_none()
                        && let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .and_then(|n| n.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        want = Some(end + 4 + length);
                    }
                    if want.is_some_and(|want| request.len() >= want) {
                        break;
                    }
                    if stream.read_buf(&mut request).await.unwrap() == 0 {
                        break;
                    }
                }
                let request = String::from_utf8(request).unwrap();
                let reply = answer(&request);
                heard.lock().unwrap().push(request);
                let mut head = format!(
                    "HTTP/1.1 {} x\r\nconnection: close\r\ncontent-length: {}\r\n",
                    reply.status,
                    reply.body.len() + usize::from(reply.cut)
                );
                for (name, value) in &reply.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                let reply = format!("{head}\r\n{}", reply.body);
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        fake
    }

    /// 次の要求への答えを、後ろに足す。
    pub fn will(&self, reply: Reply) {
        self.replies.lock().unwrap().push_back(reply);
    }

    /// 届いた要求（1 行目と header と、あれば本文）。
    pub fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }

    /// 届いた要求の path。
    pub fn paths(&self) -> Vec<String> {
        let path = |r: &String| r.split(' ').nth(1).unwrap().to_owned();
        self.heard().iter().map(path).collect()
    }
}
