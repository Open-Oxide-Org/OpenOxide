use agent_proto::codec::{
    COMPRESS_MIN, CodecError, Encoding, FrameKind, MAX_DATA_CHUNK, read_frame, read_message_within, write_chunks_as,
    write_frame, write_frame_as, write_message_as,
};
use agent_proto::message::{Open, StreamKind};
use flate2::Compression;
use flate2::write::DeflateEncoder;
use std::io::Write;

const DEFLATED_DATA: u8 = 0x80 | 2;

fn log_lines(len: usize) -> Vec<u8> {
    b"Dec 29 10:00:00 host sshd[900]: Accepted publickey for root\n"
        .iter()
        .copied()
        .cycle()
        .take(len)
        .collect()
}

fn framed(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut wire = vec![tag];
    wire.extend((payload.len() as u32).to_be_bytes());
    wire.extend(payload);
    wire
}

#[tokio::test]
async fn large_payloads_travel_deflated_and_come_back_whole() {
    let bytes = log_lines(MAX_DATA_CHUNK * 2 + 7);
    let mut wire = Vec::new();
    write_chunks_as(&mut wire, FrameKind::Data, &bytes, Encoding::Deflate)
        .await
        .unwrap();
    assert_eq!(wire[0], DEFLATED_DATA);
    assert!(wire.len() < bytes.len() / 5);

    let mut reader = wire.as_slice();
    let mut received = Vec::new();
    while let Some(frame) = read_frame(&mut reader).await.unwrap() {
        assert_eq!(frame.kind, FrameKind::Data);
        received.extend(frame.payload);
    }
    assert_eq!(received, bytes);
}

#[tokio::test]
async fn small_or_incompressible_payloads_stay_plain() {
    let noise: Vec<u8> = (0..4096u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 ^ (i.wrapping_mul(i) >> 7) as u8)
        .collect();
    for payload in [log_lines(COMPRESS_MIN - 1), noise] {
        let (mut plain, mut asked) = (Vec::new(), Vec::new());
        write_frame(&mut plain, FrameKind::Data, &payload).await.unwrap();
        write_frame_as(&mut asked, FrameKind::Data, &payload, Encoding::Deflate)
            .await
            .unwrap();
        assert!(asked.len() <= plain.len());
        assert_eq!(
            read_frame(&mut asked.as_slice()).await.unwrap().unwrap().payload,
            payload
        );
    }
}

#[tokio::test]
async fn a_peer_that_did_not_ask_gets_the_old_bytes() {
    let payload = log_lines(4096);
    let mut wire = Vec::new();
    write_frame_as(&mut wire, FrameKind::Data, &payload, Encoding::Identity)
        .await
        .unwrap();
    assert_eq!(wire, framed(2, &payload));
}

#[tokio::test]
async fn an_old_panels_open_asks_for_nothing_and_a_newer_encoding_is_ignored() {
    let old: Open = serde_json::from_str(r#"{"protocol":1,"stream":"list_units"}"#).unwrap();
    assert_eq!((old.stream, old.accept), (StreamKind::ListUnits, Encoding::Identity));
    let newer: Open = serde_json::from_str(r#"{"protocol":1,"stream":"list_units","accept":"zstd"}"#).unwrap();
    assert_eq!(newer.accept, Encoding::Unknown);
}

#[tokio::test]
async fn a_frame_that_inflates_past_its_cap_is_refused() {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(&vec![0; MAX_DATA_CHUNK * 64]).unwrap();
    let bomb = framed(DEFLATED_DATA, &encoder.finish().unwrap());
    assert!(bomb.len() < MAX_DATA_CHUNK);
    assert!(matches!(
        read_frame(&mut bomb.as_slice()).await,
        Err(CodecError::TooLarge { kind: FrameKind::Data, len }) if len == MAX_DATA_CHUNK + 1
    ));
}

#[tokio::test]
async fn the_message_limit_counts_inflated_bytes() {
    let mut wire = Vec::new();
    write_message_as(&mut wire, &"a".repeat(10_000), Encoding::Deflate)
        .await
        .unwrap();
    assert!(wire.len() < 1_000);
    let read = read_message_within::<_, String>(&mut wire.as_slice(), 1_000).await;
    assert!(matches!(read, Err(CodecError::TooLarge { .. })));
}

#[tokio::test]
async fn a_broken_deflated_frame_is_an_error() {
    let broken = framed(DEFLATED_DATA, &[0xff; 16]);
    assert!(matches!(
        read_frame(&mut broken.as_slice()).await,
        Err(CodecError::Inflate)
    ));
}
