//! The shell behind each pinned operation. Every value arrives as a positional argument, so no
//! name is ever read as shell. `$1` is always the directory, entered and then checked to be the
//! canonical one, which leaves no symlink for a later step to be led through.

/// One script per pinned operation.
pub(super) struct Scripts {
    pub list: &'static str,
    pub resolve: &'static str,
    pub read: &'static str,
    pub replace: &'static str,
    pub create_file: &'static str,
    pub create_dir: &'static str,
    pub rename: &'static str,
    pub remove: &'static str,
    pub stage: &'static str,
    pub append: &'static str,
    pub commit: &'static str,
    pub discard: &'static str,
}

pub(super) const HOST: Scripts = Scripts {
    list: LIST,
    resolve: RESOLVE,
    read: READ,
    replace: REPLACE,
    create_file: CREATE_FILE,
    create_dir: CREATE_DIR,
    rename: RENAME,
    remove: REMOVE,
    stage: STAGE,
    append: APPEND,
    commit: COMMIT,
    discard: DISCARD,
};

macro_rules! pinned {
    ($($line:expr),+ $(,)?) => {
        concat!(
            "cd -P -- \"$1\" 2>/dev/null && [ \"$(pwd -P)\" = \"$1\" ] || exit 70\n",
            $($line, "\n"),+
        )
    };
}

const LIST: &str = pinned!(
    r#"find . -maxdepth 0 -printf '' 2>/dev/null || exit 78"#,
    r#"find . -mindepth 1 -maxdepth 1 -printf '%y\0%Y\0%s\0%m\0%u\0%g\0%T@\0%f\0%l\0' 2>/dev/null | head -z -n "$2""#,
);

const RESOLVE: &str = pinned!(
    r#"target=$(readlink -e -- "./$2") || exit 76"#,
    r#"if [ -d "$target" ]; then kind=d; elif [ -f "$target" ]; then kind=f; else kind=o; fi"#,
    r#"printf '%s\0%s' "$kind" "$target""#,
);

const READ: &str = pinned!(
    r#"[ ! -L "./$2" ] && [ -f "./$2" ] || exit 71"#,
    r#"meta=$(stat -c '%s %a %Y' -- "./$2") || exit 73"#,
    r#"[ "$4" = whole ] && [ "${meta%% *}" -gt "$3" ] && exit 79"#,
    r#"printf '%s\n' "$meta""#,
    r#"dd if="./$2" iflag=nofollow bs=65536 status=none | head -c "$3""#,
);

const REPLACE: &str = pinned!(
    r#"[ -f "./$2" ] && [ ! -L "./$2" ] || exit 71"#,
    r#"[ "$(dd if="./$2" iflag=nofollow bs=65536 status=none | sha256sum | cut -d' ' -f1)" = "$3" ] || exit 72"#,
    r#"tmp=$(mktemp ./.openoxide-edit.XXXXXX) || exit 73"#,
    r#"trap 'rm -f -- "$tmp"' EXIT"#,
    r#"cp --no-dereference --attributes-only --preserve=all -- "./$2" "$tmp" && cat > "$tmp" || exit 73"#,
    r#"[ "$(stat -c %s -- "$tmp")" = "$4" ] || exit 74"#,
    r#"mv -fT -- "$tmp" "./$2" || exit 73"#,
);

const CREATE_FILE: &str = pinned!(
    r#"[ -e "./$2" ] || [ -L "./$2" ] && exit 75"#,
    r#"set -C"#,
    r#": > "./$2" || exit 73"#,
);

const CREATE_DIR: &str = pinned!(
    r#"[ -e "./$2" ] || [ -L "./$2" ] && exit 75"#,
    r#"mkdir -- "./$2" || exit 73"#,
);

// `mv -n` succeeds without moving when the target exists, so the source is checked afterwards.
const RENAME: &str = pinned!(
    r#"[ -e "./$2" ] || [ -L "./$2" ] || exit 76"#,
    r#"[ -e "./$3" ] || [ -L "./$3" ] && exit 75"#,
    r#"mv -nT -- "./$2" "./$3" || exit 73"#,
    r#"[ -e "./$2" ] || [ -L "./$2" ] && exit 75"#,
    r#"exit 0"#,
);

// A mount at or below the target is refused: `--one-file-system` does not stop at bind mounts
// that share a device.
const REMOVE: &str = pinned!(
    r#"[ -e "./$2" ] || [ -L "./$2" ] || exit 76"#,
    r#"if [ -d "./$2" ] && [ ! -L "./$2" ]; then"#,
    r#"  full="${1%/}/$2""#,
    r#"  while read -r _ _ _ _ point _; do"#,
    r#"    case "$(printf '%b' "$(printf '%s' "$point" | sed 's/\\\([0-7]\{3\}\)/\\0\1/g')")/" in "$full"/*) exit 77 ;; esac"#,
    r#"  done < /proc/self/mountinfo"#,
    r#"  rm -rf --one-file-system -- "./$2" || exit 73"#,
    r#"else"#,
    r#"  rm -f -- "./$2" || exit 73"#,
    r#"fi"#,
);

const STAGE: &str = pinned!(
    r#"[ -e "./$2" ] || [ -L "./$2" ] && exit 75"#,
    r#"tmp=$(mktemp ./.openoxide-upload.XXXXXX) || exit 73"#,
    r#"printf '%s' "${tmp#./}""#,
);

const APPEND: &str = pinned!(
    r#"[ -f "./$2" ] && [ ! -L "./$2" ] || exit 71"#,
    r#"dd of="./$2" oflag=append,nofollow conv=notrunc status=none || exit 73"#,
);

const COMMIT: &str = pinned!(
    r#"[ -f "./$2" ] && [ ! -L "./$2" ] || exit 71"#,
    r#"[ "$(stat -c %s -- "./$2")" = "$4" ] || exit 74"#,
    r#"[ "$(sha256sum < "./$2" | cut -d' ' -f1)" = "$5" ] || exit 74"#,
    r#"[ -e "./$3" ] || [ -L "./$3" ] && exit 75"#,
    r#"chmod 0644 -- "./$2" && mv -nT -- "./$2" "./$3" || exit 73"#,
    r#"[ -e "./$2" ] && exit 75"#,
    r#"exit 0"#,
);

const DISCARD: &str = pinned!(r#"rm -f -- "./$2" || exit 73"#);

pub(super) use pinned;
