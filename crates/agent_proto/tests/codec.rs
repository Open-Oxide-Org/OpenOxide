use agent_proto::codec::{
    CodecError, Frame, FrameKind, MAX_DATA_CHUNK, MAX_FRAME_LEN, read_frame, read_message, write_chunks, write_frame,
};

#[tokio::test]
async fn frames_round_trip_and_end_cleanly() {
    let mut wire = Vec::new();
    write_frame(&mut wire, FrameKind::Data, b"ls\n").await.unwrap();
    write_frame(&mut wire, FrameKind::Stderr, b"").await.unwrap();
    assert_eq!(&wire[..8], &[2, 0, 0, 0, 3, b'l', b's', b'\n']);

    let mut reader = wire.as_slice();
    let first = read_frame(&mut reader).await.unwrap();
    assert_eq!(
        first,
        Some(Frame {
            kind: FrameKind::Data,
            payload: b"ls\n".to_vec()
        })
    );
    assert_eq!(read_frame(&mut reader).await.unwrap().unwrap().payload, b"");
    assert_eq!(read_frame(&mut reader).await.unwrap(), None);
}

#[tokio::test]
async fn long_data_is_split_into_chunks() {
    let bytes: Vec<u8> = (0..MAX_DATA_CHUNK * 2 + 7).map(|i| i as u8).collect();
    let mut wire = Vec::new();
    write_chunks(&mut wire, FrameKind::Data, &bytes).await.unwrap();

    let mut reader = wire.as_slice();
    let (mut sizes, mut received) = (Vec::new(), Vec::new());
    while let Some(frame) = read_frame(&mut reader).await.unwrap() {
        sizes.push(frame.payload.len());
        received.extend(frame.payload);
    }
    assert_eq!(sizes, [MAX_DATA_CHUNK, MAX_DATA_CHUNK, 7]);
    assert_eq!(received, bytes);
}

#[tokio::test]
async fn oversized_frames_are_refused_from_the_header_alone() {
    for (kind, limit) in [(1u8, MAX_FRAME_LEN), (2, MAX_DATA_CHUNK)] {
        let mut wire = vec![kind];
        wire.extend((limit as u32 + 1).to_be_bytes());
        let refused = read_frame(&mut wire.as_slice()).await;
        assert!(matches!(refused, Err(CodecError::TooLarge { .. })), "{refused:?}");
    }

    let too_long = vec![0; MAX_DATA_CHUNK + 1];
    let refused = write_frame(&mut Vec::new(), FrameKind::Data, &too_long).await;
    assert!(matches!(refused, Err(CodecError::TooLarge { .. })));
}

#[tokio::test]
async fn bad_input_is_an_error() {
    let unknown = read_frame(&mut [9u8, 0, 0, 0, 0].as_slice()).await;
    assert!(matches!(unknown, Err(CodecError::UnknownKind(9))));

    for truncated in [&[1u8, 0, 0][..], &[2, 0, 0, 0, 4, b'a']] {
        assert!(matches!(read_frame(&mut &truncated[..]).await, Err(CodecError::Io(_))));
    }

    let data_frame = [2u8, 0, 0, 0, 0];
    let wrong_kind = read_message::<_, u64>(&mut data_frame.as_slice()).await;
    assert!(matches!(wrong_kind, Err(CodecError::UnexpectedKind(FrameKind::Data))));
}
