//! One mq-bridge REQ/REP channel for commands, status and acknowledged binary blocks.
//! Enrollment has its own short-lived endpoint and cannot dispatch app commands.
use super::{
    Operation, Shared,
    pairing::{Invitation, Keys, nonce},
    protocol::{V1_0, VERSION, Version},
};
use anyhow::{Context, Result, bail, ensure};
use mq_bridge::{
    CanonicalMessage,
    endpoints::zeromq::{ZeroMqOmqConsumer, ZeroMqOmqPublisher, curve},
    models::{ZeroMqConfig, ZeroMqCurveConfig, ZeroMqFormat, ZeroMqSocketType},
    traits::{MessageConsumer, MessageDisposition, MessagePublisher, SentBatch},
};
use std::{sync::Arc, time::Duration};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(super) struct PeerRejected(String);

async fn listen(keys: &Keys, peer: Option<&str>, port: u16) -> Result<ZeroMqOmqConsumer> {
    let addr = if cfg!(test) { "127.0.0.1" } else { "0.0.0.0" };
    ZeroMqOmqConsumer::new(&ZeroMqConfig {
        url: format!("tcp://{addr}:{port}"),
        bind: true,
        socket_type: Some(ZeroMqSocketType::Rep),
        format: ZeroMqFormat::Raw,
        curve: Some(ZeroMqCurveConfig {
            secret_key: keys.secret.clone(),
            allowed_clients: peer.into_iter().map(str::to_owned).collect(),
            ..Default::default()
        }),
        linger_ms: Some(250),
        ..Default::default()
    })
    .await
}

/// Replies with a JSON status line followed by the raw result bytes.
async fn answer(
    server: &mut ZeroMqOmqConsumer,
    handle: impl FnOnce(&[u8]) -> Result<Vec<u8>> + Send + 'static,
) -> Result<bool> {
    let batch = server.receive_batch(1).await?;
    let request = batch.messages.into_iter().next().context("Empty ZeroMQ batch")?;
    let result = tokio::task::spawn_blocking(move || handle(&request.payload)).await?.map_err(|e| e.to_string());
    let ok = result.is_ok();
    let (status, body) = match result {
        Ok(body) => (Ok(()), body),
        Err(error) => (Err(error), vec![]),
    };
    let mut frame = serde_json::to_vec::<Result<(), String>>(&status)?;
    frame.push(b'\n');
    frame.extend_from_slice(&body);
    (batch.commit)(vec![MessageDisposition::Reply(CanonicalMessage::from_vec(frame))]).await?;
    Ok(ok)
}

pub(super) async fn serve(shared: Arc<Shared>, keys: &Keys, peer: &str) -> Result<()> {
    let peer_epoch = shared.received.lock().unwrap().0;
    let mut server = listen(keys, Some(peer), 50051).await?;
    loop {
        let s = shared.clone();
        answer(&mut server, move |data| {
            ensure!(data.len() <= super::transfer::CHUNK + 4096, "Frame too large");
            let end = data.iter().take(4096).position(|b| *b == b'\n').context("Missing header")?;
            let (version, id, operation): (Version, String, serde_json::Value) =
                serde_json::from_slice(&data[..end]).context("Invalid or unversioned Guitar Pal request")?;
            version.check()?;
            let op: Operation = serde_json::from_value(operation).context("Unsupported Guitar Pal command")?;
            version.check_command(op.introduced())?;
            s.handle(id, op, &data[end + 1..], Some(peer_epoch))
        })
        .await?;
    }
}

pub(super) async fn enroll(keys: &Keys, token: String) -> Result<String> {
    let mut server = listen(keys, None, 50052).await?;
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let secret = token.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            if answer(&mut server, move |data| {
                ensure!(data.len() < 512, "Invalid invitation");
                let (version, provided, key): (Version, String, String) =
                    serde_json::from_slice(data).context("Invalid or unversioned Guitar Pal pairing request")?;
                version.check()?;
                ensure!(provided == secret && curve::validate_public_z85(&key).is_ok(), "Invalid invitation");
                tx.send(key).map_err(|_| anyhow::anyhow!("Pairing expired"))?;
                Ok(vec![])
            })
            .await?
            {
                return Ok(rx.await?);
            }
        }
    })
    .await
    .context("Pairing expired")?
}

pub(super) struct Client {
    publisher: ZeroMqOmqPublisher,
    version: Version,
}

impl Client {
    pub async fn connect(keys: &Keys, invite: &Invitation) -> Result<Self> {
        let publisher = ZeroMqOmqPublisher::new(&ZeroMqConfig {
            url: format!("tcp://{}", invite.address),
            socket_type: Some(ZeroMqSocketType::Req),
            format: ZeroMqFormat::Raw,
            request_timeout_ms: Some(if cfg!(test) { 1200 } else { 6000 }),
            curve: Some(ZeroMqCurveConfig {
                secret_key: keys.secret.clone(),
                server_key: Some(invite.server_key.clone()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await?;
        Ok(Self { publisher, version: V1_0 })
    }
    pub async fn negotiate(&mut self) -> Result<()> {
        let reply = self.call(Operation::Hello, &[]).await?;
        self.version = VERSION.common(serde_json::from_slice(&reply)?)?;
        Ok(())
    }

    pub async fn pair(keys: &Keys, invite: &Invitation) -> Result<()> {
        let mut pairing = invite.clone();
        pairing.address.set_port(50052);
        let client = Self::connect(keys, &pairing).await?;
        client.send(serde_json::to_vec(&(V1_0, &invite.token, &keys.public))?).await?;
        Ok(())
    }
    pub async fn call(&self, op: Operation, payload: &[u8]) -> Result<Vec<u8>> {
        self.version.check_command(op.introduced())?;
        let mut frame = serde_json::to_vec(&(self.version, nonce()?, op))?;
        frame.push(b'\n');
        frame.extend_from_slice(payload);
        self.send(frame).await
    }
    async fn send(&self, data: Vec<u8>) -> Result<Vec<u8>> {
        let sent = self.publisher.send_batch(vec![CanonicalMessage::from_vec(data)]).await?;
        let SentBatch::Partial { responses: Some(messages), failed } = sent else { bail!("Mac did not reply") };
        ensure!(failed.is_empty() && messages.len() == 1, "Mac did not confirm request");
        let reply = &messages[0].payload;
        let end = reply.iter().position(|b| *b == b'\n').context("Missing reply header")?;
        serde_json::from_slice::<Result<(), String>>(&reply[..end])?.map_err(PeerRejected)?;
        Ok(reply[end + 1..].to_vec())
    }
}

#[tokio::test]
async fn request_after_timeout_receives_its_own_reply() -> Result<()> {
    let dir = std::env::temp_dir().join(nonce()?);
    let mac = Keys::load(&dir)?;
    let phone = Keys::load(&dir.join("phone"))?;
    let address = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let invite = Invitation {
        version: Some(VERSION),
        address: address.to_string().parse()?,
        server_key: mac.public.clone(),
        token: String::new(),
    };
    let mut server = listen(&mac, Some(&phone.public), address.port()).await?;
    let client = Client::connect(&phone, &invite).await?;
    let respond = async {
        answer(&mut server, |_| {
            std::thread::sleep(Duration::from_millis(1500));
            Ok(b"late".to_vec())
        })
        .await?;
        answer(&mut server, |_| Ok(b"current".to_vec())).await?;
        Ok::<(), anyhow::Error>(())
    };
    let request = async {
        assert!(client.call(Operation::Status, &[]).await.is_err());
        assert_eq!(client.call(Operation::Status, &[]).await?, b"current");
        Ok::<(), anyhow::Error>(())
    };
    let result = tokio::try_join!(respond, request);
    std::fs::remove_dir_all(dir)?;
    result?;
    Ok(())
}

#[tokio::test]
async fn pair_and_reject_an_unknown_phone() -> Result<()> {
    let dir = std::env::temp_dir().join(nonce()?);
    let mac = Keys::load(&dir)?;
    let phone = Keys::load(&dir.join("phone"))?;
    let stranger = Keys::load(&dir.join("stranger"))?;
    let invite = Invitation {
        version: Some(VERSION),
        address: "127.0.0.1:50051".parse()?,
        server_key: mac.public.clone(),
        token: nonce()?,
    };
    let text = serde_json::to_string(&invite)?;
    let qr = super::qr(&text);
    let w = qr.len().isqrt();
    let enlarged: Vec<_> = (0..w * w * 16).map(|i| qr[i / (w * 16) * w + (i % (w * 4)) / 4]).collect();
    assert_eq!(super::scan(w * 4, &enlarged), Some(text));
    let pairing = async {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let mut endpoint = invite.clone();
        endpoint.address.set_port(50052);
        let incompatible = Client::connect(&stranger, &endpoint).await?;
        let version = serde_json::json!({"major": 2, "minor": 0});
        let request = serde_json::to_vec(&(version, &invite.token, &stranger.public))?;
        assert!(incompatible.send(request).await.unwrap_err().to_string().contains("Incompatible"));
        Client::pair(&phone, &invite).await
    };
    let (peer, ()) = tokio::try_join!(enroll(&mac, invite.token.clone()), pairing)?;
    assert_eq!(peer, phone.public);
    let shared = Arc::new(Shared { songs_dir: dir.join("mac-songs"), ..Shared::default() });
    let (mut desk, mut io, _reports) = crate::looper::Desk::new();
    let mut looper = fx::looper::Looper::new(48000.);
    desk.attach(48000., looper.state());
    desk.load(0, vec![0.1; 192000].into_boxed_slice(), 1).map_err(anyhow::Error::msg)?;
    let desk = Arc::new(std::sync::Mutex::new(desk));
    *shared.desk.lock().unwrap() = Arc::downgrade(&desk);
    let local = Shared { songs_dir: dir.join("phone-songs"), ..Shared::default() };
    let (mut phone_desk, mut phone_io, _phone_reports) = crate::looper::Desk::new();
    let mut phone_looper = fx::looper::Looper::new(48000.);
    phone_desk.attach(48000., phone_looper.state());
    phone_desk.tempo(96., 4).map_err(anyhow::Error::msg)?;
    phone_desk.load(0, vec![0.5; 240000].into_boxed_slice(), 1).map_err(anyhow::Error::msg)?;
    let phone_desk = Arc::new(std::sync::Mutex::new(phone_desk));
    *local.desk.lock().unwrap() = Arc::downgrade(&phone_desk);
    let audio = async {
        loop {
            while let Some((cmd, late)) = phone_io.next_command() {
                phone_looper.command_late(cmd, late, &mut phone_io);
            }
            phone_looper.process(&mut [0.; 512], &mut [0.; 512], &mut phone_io);
            while let Some((cmd, late)) = io.next_command() {
                looper.command_late(cmd, late, &mut io);
            }
            looper.process(&mut [0.; 512], &mut [0.; 512], &mut io);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let check = async {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let mut c = Client::connect(&phone, &invite).await?;
        c.negotiate().await?;
        for _ in 0..2 {
            super::sync::exchange(&local, &c, [1, 0, 0, 0, 0, 0, 0, 0]).await?;
        }
        for (root, bpm, value) in [(&local.songs_dir, 120., 0.1), (&shared.songs_dir, 96., 0.5)] {
            let names = crate::song::list(root);
            assert_eq!(names.len(), 1, "An unchanged sync must not create duplicates");
            let folder = root.join(&names[0]);
            let song = crate::song::read(&folder)?;
            assert_eq!(song.bpm, bpm);
            assert_eq!(song.names[0], "Intro");
            let (_, samples) = crate::song::read_wav(&folder.join(&song.loops[0].file))?;
            assert_eq!(samples[0], value);
        }
        // The Mac has a local part in slot 0, but no mapping for the phone's part.
        let mapped: bool = serde_json::from_slice(&c.call(Operation::PlayPhonePart(0), &[]).await?)?;
        assert!(!mapped);
        assert!(c.call(Operation::Play(7), &[]).await.unwrap_err().to_string().contains("is empty"));
        assert!(serde_json::from_slice::<Version>(&c.call(Operation::Hello, &[]).await?)? == VERSION);
        // A complete 48 kHz stereo bar spans several binary messages.
        let header: super::Header = serde_json::from_value(serde_json::json!({
            "revision": 42, "slot": 0, "name": "Verse", "rate": 48000,
            "bars": 1, "bpm": 120.0, "meter": 4, "bytes": 768000
        }))?;
        c.call(Operation::Begin(header.clone()), &[]).await?;
        c.call(Operation::Data(0), &[0; 8]).await?;
        for (version, op, expected) in [
            (serde_json::json!({"major": 2, "minor": 0}), "Stop", "Incompatible"),
            (serde_json::json!({"major": 1, "minor": 2}), "Stop", "Incompatible"),
            (serde_json::to_value(VERSION)?, "FutureCommand", "Unsupported Guitar Pal command"),
        ] {
            let mut request = serde_json::to_vec(&(version, nonce()?, op))?;
            request.push(b'\n');
            assert!(c.send(request).await.unwrap_err().to_string().contains(expected));
        }
        let mut legacy = serde_json::to_vec(&(nonce()?, Operation::Stop))?;
        legacy.push(b'\n');
        assert!(c.send(legacy).await.unwrap_err().to_string().contains("unversioned"));
        // None of the rejected requests cancelled the upload.
        c.call(Operation::Data(8), &[0; 8]).await?;
        c.call(Operation::Stop, &[]).await?;
        assert!(c.call(Operation::Data(16), &[0; 8]).await.is_err());
        c.call(Operation::Begin(header.clone()), &[]).await?;
        let block = super::transfer::CHUNK;
        for offset in (0..768000).step_by(block) {
            c.call(Operation::Data(offset), &vec![0; block.min(768000 - offset)]).await?;
        }
        let destination: usize = serde_json::from_slice(&c.call(Operation::Commit, &[]).await?)?;
        assert_eq!(destination, 1);
        let mapped: bool = serde_json::from_slice(&c.call(Operation::PlayPhonePart(0), &[]).await?)?;
        assert!(mapped);
        c.call(Operation::RenamePhonePart { slot: 0, name: "Chorus".into() }, &[]).await?;
        assert_eq!(desk.lock().unwrap().slots().names()[1], "Chorus");
        let status: super::Snapshot = serde_json::from_slice(&c.call(Operation::Status, &[]).await?)?;
        assert_eq!(status.playing, Some(1));
        assert_eq!(status.slots[0], 1);
        assert_eq!(status.slots[1], 1);
        assert!(status.delete_phone_part);

        let replacement = super::Header { revision: 43, name: "Chorus".into(), ..header };
        c.call(Operation::Begin(replacement.clone()), &[]).await?;
        let pcm: Vec<_> = (0..192000).flat_map(|_| 0.25f32.to_le_bytes()).collect();
        for (i, chunk) in pcm.chunks(block).enumerate() {
            c.call(Operation::Data(i * block), chunk).await?;
        }
        let destination: usize = serde_json::from_slice(&c.call(Operation::Commit, &[]).await?)?;
        assert_eq!(destination, 1, "The retake must replace the mapped Mac slot");
        let (header, audio, _) = tokio::task::spawn_blocking({
            let desk = desk.clone();
            move || super::transfer::export(&desk, 1)
        })
        .await??;
        assert_eq!(header.name, "Chorus");
        assert_eq!(&audio[..4], &0.25f32.to_le_bytes());

        // The phone deleted its part while it was offline: after a reconnect it asks again.
        super::pairing::save(&dir.join("phone/mac.json"), &invite)?;
        local.uploaded.lock().unwrap().0 = Some(invite.server_key.clone());
        local.deletes.lock().unwrap()[0] = true;
        let (_actions, rx) = tokio::sync::mpsc::channel(1);
        let confirmed = async {
            while local.deletes.lock().unwrap()[0] {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let phone_dir = dir.join("phone");
        tokio::select! {
            r = super::session::connect(&local, &phone_dir, None, rx) => r?,
            r = tokio::time::timeout(Duration::from_secs(10), confirmed) => r?,
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
        let status: super::Snapshot = serde_json::from_slice(&c.call(Operation::Status, &[]).await?)?;
        assert_eq!(status.slots, [1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(c.call(Operation::DeletePhonePart(0), &[]).await?, b"null", "Nothing is left to delete");

        c.call(Operation::Begin(super::Header { revision: 44, ..replacement }), &[]).await?;
        for (i, chunk) in pcm.chunks(block).enumerate() {
            c.call(Operation::Data(i * block), chunk).await?;
        }
        c.call(Operation::Commit, &[]).await?;
        desk.lock().unwrap().rename("Chorus", "Mine").map_err(anyhow::Error::msg)?;
        assert_eq!(c.call(Operation::DeletePhonePart(0), &[]).await?, b"1", "A part changed on the Mac stays");
        let mut stop = serde_json::to_vec(&(VERSION, nonce()?, Operation::Stop))?;
        stop.push(b'\n');
        c.send(stop.clone()).await?;
        assert!(c.send(stop).await.unwrap_err().to_string().contains("Duplicate"));
        if let Ok(c) = Client::connect(&stranger, &invite).await {
            assert!(c.call(Operation::Status, &[]).await.is_err());
        }
        shared.clear_received();
        assert!(c.call(Operation::PlayPhonePart(0), &[]).await.unwrap_err().to_string().contains("Pairing changed"));
        let epoch = shared.received.lock().unwrap().0;
        let mapped = shared.handle(nonce()?, Operation::PlayPhonePart(0), &[], Some(epoch))?;
        assert!(!serde_json::from_slice::<bool>(&mapped)?);
        Ok::<(), anyhow::Error>(())
    };
    tokio::select! {
        r=serve(shared.clone(),&mac,&peer)=>r?,
        _=audio=>unreachable!(),
        r=check=>r?,
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
