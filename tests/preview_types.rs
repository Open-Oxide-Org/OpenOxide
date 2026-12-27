use app::http::dto::preview::PreviewType;

#[test]
fn previewable_extensions_map_to_their_mime_type() {
    for (path, mime) in [
        ("/a.png", "image/png"),
        ("/a.JPG", "image/jpeg"),
        ("/a.jpeg", "image/jpeg"),
        ("/a.webp", "image/webp"),
        ("/a.gif", "image/gif"),
        ("/a.ico", "image/x-icon"),
        ("/a.avif", "image/avif"),
        ("/a.bmp", "image/bmp"),
        ("/a.svg", "image/svg+xml"),
        ("/a.mp3", "audio/mpeg"),
        ("/a.wav", "audio/wav"),
        ("/a.ogg", "audio/ogg"),
        ("/a.m4a", "audio/mp4"),
        ("/a.flac", "audio/flac"),
        ("/a.aac", "audio/aac"),
        ("/a.mp4", "video/mp4"),
        ("/a.webm", "video/webm"),
        ("/a.mov", "video/quicktime"),
        ("/dir.v2/a.pdf", "application/pdf"),
    ] {
        assert_eq!(
            PreviewType::from_path(path).map(PreviewType::mime),
            Some(mime),
            "{path}"
        );
    }
}

#[test]
fn pages_scripts_archives_and_bare_names_are_never_previewed() {
    for path in [
        "/a.html",
        "/a.xhtml",
        "/a.xml",
        "/a.js",
        "/a.zip",
        "/a.txt",
        "/png",
        "/dir.png/a",
    ] {
        assert_eq!(PreviewType::from_path(path), None, "{path}");
    }
}
