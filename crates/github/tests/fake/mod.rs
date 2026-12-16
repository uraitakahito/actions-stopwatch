//! 偽の GitHub。決めた順に答え、届いた要求を控える。cli の試験も使う。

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
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            replies: Arc::default(),
            heard: Arc::default(),
        };
        let (replies, heard) = (fake.replies.clone(), fake.heard.clone());
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    if stream.read_buf(&mut request).await.unwrap() == 0 {
                        break;
                    }
                }
                heard
                    .lock()
                    .unwrap()
                    .push(String::from_utf8(request).unwrap());
                // 決めていない要求には 500 を返し、試験を落とす。
                let reply = replies.lock().unwrap().pop_front();
                let reply = reply.unwrap_or_else(|| Reply::new(500, "決めていない要求"));
                let mut head = format!(
                    "HTTP/1.1 {} x\r\nconnection: close\r\ncontent-length: {}\r\n",
                    reply.status,
                    reply.body.len() + usize::from(reply.cut)
                );
                for (name, value) in &reply.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                let answer = format!("{head}\r\n{}", reply.body);
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        fake
    }

    /// 次の要求への答えを、後ろに足す。
    pub fn will(&self, reply: Reply) {
        self.replies.lock().unwrap().push_back(reply);
    }

    /// 届いた要求（1 行目と header）。
    pub fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }

    /// 届いた要求の path。
    pub fn paths(&self) -> Vec<String> {
        let path = |r: &String| r.split(' ').nth(1).unwrap().to_owned();
        self.heard().iter().map(path).collect()
    }
}
