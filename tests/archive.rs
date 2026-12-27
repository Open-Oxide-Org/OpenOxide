use std::io::{Cursor, Read, Write};

use app::services::deploy::archive::{inspect, inspect_with_limit, repack};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use tar::{Archive, Builder, EntryType, Header};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const MIB: usize = 1024 * 1024;

enum Entry<'a> {
    File(&'a str, &'a [u8]),
    Link(&'a str, &'a str),
}

fn tar_of(entries: &[Entry]) -> Vec<u8> {
    let mut builder = Builder::new(Vec::new());
    for entry in entries {
        let mut header = Header::new_ustar();
        header.set_mode(0o755);
        header.set_mtime(1_000);
        match entry {
            Entry::File(name, content) => {
                header.set_size(content.len() as u64);
                builder.append_data(&mut header, name, *content).unwrap();
            }
            Entry::Link(name, target) => {
                header.set_entry_type(EntryType::Symlink);
                header.set_size(0);
                builder.append_link(&mut header, name, target).unwrap();
            }
        }
    }
    builder.into_inner().unwrap()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o755);
    for (name, content) in files {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// Rewrites every declared uncompressed size to one byte.
fn understate(mut zip: Vec<u8>) -> Vec<u8> {
    for at in 0..zip.len() - 4 {
        let field = match &zip[at..at + 4] {
            b"PK\x03\x04" => at + 22,
            b"PK\x01\x02" => at + 24,
            _ => continue,
        };
        zip[field..field + 4].copy_from_slice(&1u32.to_le_bytes());
    }
    zip
}

/// `(path, content or link target, mode)` of every entry in a repacked archive.
fn unpacked(repacked: &[u8]) -> Vec<(String, String, u32)> {
    let mut archive = Archive::new(GzDecoder::new(repacked));
    archive
        .entries()
        .unwrap()
        .map(|entry| {
            let mut entry = entry.unwrap();
            let path = entry.path().unwrap().to_string_lossy().into_owned();
            let mode = entry.header().mode().unwrap();
            let mut content = match entry.link_name().unwrap() {
                Some(target) => target.to_string_lossy().into_owned(),
                None => String::new(),
            };
            entry.read_to_string(&mut content).unwrap();
            (path, content, mode)
        })
        .collect()
}

#[test]
fn a_zip_bomb_is_measured_by_what_it_really_unpacks_to() {
    let zeros = vec![0u8; 4 * MIB];
    let bomb = zip_of(&[("app/a", &zeros), ("app/b", &zeros)]);
    assert!(bomb.len() < 64 * 1024);

    assert!(inspect_with_limit(&bomb, 8 * MIB as u64).is_ok());
    let refused = inspect_with_limit(&bomb, 8 * MIB as u64 - 1).unwrap_err();
    assert!(refused.contains("unpacks to more than"), "{refused}");

    // The declared sizes say two bytes in all; they are not believed.
    let lying = understate(bomb);
    assert_eq!(
        ZipArchive::new(Cursor::new(&lying))
            .unwrap()
            .by_index_raw(0)
            .unwrap()
            .size(),
        1
    );
    assert!(inspect_with_limit(&lying, MIB as u64).is_err());
}

#[test]
fn a_compressed_tar_is_measured_the_same_way() {
    let zeros = vec![0u8; 4 * MIB];
    let bomb = gzip(&tar_of(&[Entry::File("app/a", &zeros)]));

    assert!(inspect_with_limit(&bomb, 4 * MIB as u64).is_ok());
    let refused = inspect_with_limit(&bomb, MIB as u64).unwrap_err();
    assert!(refused.contains("unpacks to more than"), "{refused}");
}

#[test]
fn oversized_tar_metadata_is_refused() {
    let name = "a/".repeat(MIB);
    let mut builder = Builder::new(Vec::new());
    let mut header = Header::new_gnu();
    header.set_entry_type(EntryType::GNULongName);
    header.set_size(name.len() as u64);
    header.set_cksum();
    builder.append(&header, name.as_bytes()).unwrap();
    let mut header = Header::new_gnu();
    header.set_size(0);
    builder.append_data(&mut header, "file", std::io::empty()).unwrap();

    assert!(inspect(&gzip(&builder.into_inner().unwrap())).is_err());
}

#[test]
fn links_cannot_escape_through_other_links() {
    let chains = [
        // Lexically inside, but `s1` is the root, so `s1/..` is above it.
        tar_of(&[Entry::Link("a/s1", ".."), Entry::Link("a/s2", "s1/..")]),
        tar_of(&[Entry::Link("d/x", "."), Entry::Link("d/x/x/y", "../../..")]),
        tar_of(&[Entry::Link("app", "."), Entry::File("app/evil", b"x")]),
        tar_of(&[Entry::File("app/evil", b"x"), Entry::Link("app", ".")]),
        tar_of(&[Entry::Link("f", "g"), Entry::File("f", b"x")]),
    ];
    for bytes in chains {
        assert!(inspect(&bytes).is_err());
        assert!(repack(&bytes).is_err());
    }

    let fine = tar_of(&[
        Entry::File("app/real/a", b"x"),
        Entry::Link("app/one", "real"),
        Entry::Link("app/two", "one"),
    ]);
    assert!(inspect(&fine).is_ok());
}

#[test]
fn repacking_keeps_content_modes_links_and_long_names() {
    let long = format!("app/{}/file", "d".repeat(150));
    let source = tar_of(&[
        Entry::File("./app/run.sh", b"#!/bin/sh\n"),
        Entry::File(&long, b"deep"),
        Entry::Link("app/link", "run.sh"),
    ]);
    let expected = vec![
        ("app/run.sh".to_string(), "#!/bin/sh\n".to_string(), 0o755),
        (long.clone(), "deep".to_string(), 0o755),
        ("app/link".to_string(), "run.sh".to_string(), 0o755),
    ];
    assert_eq!(unpacked(&repack(&source).unwrap()), expected);
    assert_eq!(unpacked(&repack(&gzip(&source)).unwrap()), expected);

    let zipped = zip_of(&[("app/./run.sh", b"#!/bin/sh\n"), ("app/é.txt", b"hi")]);
    assert_eq!(
        unpacked(&repack(&zipped).unwrap()),
        vec![
            ("app/run.sh".to_string(), "#!/bin/sh\n".to_string(), 0o755),
            ("app/é.txt".to_string(), "hi".to_string(), 0o755),
        ]
    );
}

#[test]
fn nothing_is_repacked_from_an_archive_that_is_refused() {
    assert!(repack(&zip_of(&[("ok", b"x"), ("../evil", b"x")])).is_err());
    assert!(repack(b"PK\x03\x04 nothing else").is_err());
    let damaged = gzip(&tar_of(&[Entry::File("a", &[7u8; 4096])]));
    assert!(repack(&damaged[..damaged.len() / 2]).is_err());
}
