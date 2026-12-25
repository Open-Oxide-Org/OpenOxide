//! The host's version label hashes its own binary piece by piece.
use host_runner::hash::{sha256_file, sha256_hex};

#[test]
fn hashing_in_pieces_matches_hashing_the_whole_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("binary");
    for length in [0, 1, 8 * 1024, 8 * 1024 + 1, 100_000] {
        let bytes: Vec<u8> = (0..length).map(|n| (n % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(sha256_file(&path).unwrap(), sha256_hex(&bytes), "{length} bytes");
    }
}
