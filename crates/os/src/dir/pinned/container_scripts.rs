//! The pinned operations for a container, where the tools may be BusyBox's: no `find -printf`,
//! `readlink -e`, `dd iflag=nofollow`, `mv -T` or `rm --one-file-system`.
//!
//! A redirection that fails on a special builtin such as `:` ends `sh` at once, so files are
//! created from a subshell to keep the exit code.

use super::scripts::{Scripts, pinned};

pub(super) const CONTAINER: Scripts = Scripts {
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

pub(super) const PROBE: &str =
    pinned!(r#"for tool in stat readlink head sha256sum mktemp; do command -v "$tool" >/dev/null || exit 78; done"#,);

// The same nine NUL-terminated fields `find -printf` gives on a host.
const LIST: &str = pinned!(
    r#"max=$(($2 / 9)); n=0"#,
    r#"for name in * .*; do"#,
    r#"  case $name in .|..) continue ;; esac"#,
    r#"  [ -e "./$name" ] || [ -L "./$name" ] || continue"#,
    r#"  [ "$n" -lt "$max" ] || break"#,
    r#"  meta=$(stat -c '%s %a %Y %U %G' -- "./$name" 2>/dev/null) || continue"#,
    r#"  link="#,
    r#"  if [ -d "./$name" ]; then target=d; elif [ -f "./$name" ]; then target=f; elif [ -e "./$name" ]; then target=o; else target=N; fi"#,
    r#"  if [ -L "./$name" ]; then kind=l; link=$(readlink "./$name"); else kind=$target; fi"#,
    r#"  set -- $meta"#,
    r#"  printf '%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s\0' "$kind" "$target" "$1" "$2" "$4" "$5" "$3" "$name" "$link""#,
    r#"  n=$((n + 1))"#,
    r#"done"#,
);

const RESOLVE: &str = pinned!(
    r#"target=$(readlink -f -- "./$2") && [ -e "$target" ] || exit 76"#,
    r#"if [ -d "$target" ]; then kind=d; elif [ -f "$target" ]; then kind=f; else kind=o; fi"#,
    r#"printf '%s\0%s' "$kind" "$target""#,
);

const READ: &str = pinned!(
    r#"[ ! -L "./$2" ] && [ -f "./$2" ] || exit 71"#,
    r#"meta=$(stat -c '%s %a %Y' -- "./$2") || exit 73"#,
    r#"[ "$4" = whole ] && [ "${meta%% *}" -gt "$3" ] && exit 79"#,
    r#"printf '%s\n' "$meta""#,
    r#"head -c "$3" < "./$2""#,
);

// Docker bind-mounts single files such as `/etc/hosts`; nothing can be renamed over those.
macro_rules! refuse_mounted {
    () => {
        r#"full="${1%/}/$2"
while read -r _ _ _ _ point _; do
  case "$(printf '%b' "$(printf '%s' "$point" | sed 's/\\\([0-7]\{3\}\)/\\0\1/g')")/" in "$full"/*) exit 77 ;; esac
done < /proc/self/mountinfo"#
    };
}

const REPLACE: &str = pinned!(
    r#"[ -f "./$2" ] && [ ! -L "./$2" ] || exit 71"#,
    r#"[ "$(sha256sum < "./$2" | cut -d' ' -f1)" = "$3" ] || exit 72"#,
    refuse_mounted!(),
    r#"mode=$(stat -c %a -- "./$2") || exit 73"#,
    r#"tmp=$(mktemp ./.openoxide-edit.XXXXXX) || exit 73"#,
    r#"trap 'rm -f -- "$tmp"' EXIT"#,
    r#"cp -p -- "./$2" "$tmp" && cat > "$tmp" && chmod "$mode" "$tmp" || exit 73"#,
    r#"[ "$(stat -c %s -- "$tmp")" = "$4" ] || exit 74"#,
    r#"mv -f -- "$tmp" "./$2" || exit 73"#,
);

// New entries take the folder's owner, so the application that owns the folder can use them.
const CREATE_FILE: &str = pinned!(
    r#"[ -e "./$2" ] || [ -L "./$2" ] && exit 75"#,
    r#"(set -C; : > "./$2") || exit 73"#,
    r#"chown "$(stat -c %u:%g .)" "./$2" 2>/dev/null || true"#,
);

const CREATE_DIR: &str = pinned!(
    r#"[ -e "./$2" ] || [ -L "./$2" ] && exit 75"#,
    r#"mkdir -- "./$2" || exit 73"#,
    r#"chown "$(stat -c %u:%g .)" "./$2" 2>/dev/null || true"#,
);

const RENAME: &str = pinned!(
    r#"[ -e "./$2" ] || [ -L "./$2" ] || exit 76"#,
    r#"[ -e "./$3" ] || [ -L "./$3" ] && exit 75"#,
    refuse_mounted!(),
    r#"mv -n -- "./$2" "./$3" || exit 73"#,
    r#"[ -e "./$2" ] || [ -L "./$2" ] && exit 75"#,
    r#"exit 0"#,
);

// The mount check covers volumes at or below the target, which `rm -rf` would empty.
const REMOVE: &str = pinned!(
    r#"[ -e "./$2" ] || [ -L "./$2" ] || exit 76"#,
    refuse_mounted!(),
    r#"rm -rf -- "./$2" || exit 73"#,
);

const STAGE: &str = pinned!(
    r#"[ -e "./$2" ] || [ -L "./$2" ] && exit 75"#,
    r#"tmp=$(mktemp ./.openoxide-upload.XXXXXX) || exit 73"#,
    r#"printf '%s' "${tmp#./}""#,
);

const APPEND: &str = pinned!(
    r#"[ -f "./$2" ] && [ ! -L "./$2" ] || exit 71"#,
    r#"cat >> "./$2" || exit 73"#,
);

const COMMIT: &str = pinned!(
    r#"[ -f "./$2" ] && [ ! -L "./$2" ] || exit 71"#,
    r#"[ "$(stat -c %s -- "./$2")" = "$4" ] || exit 74"#,
    r#"[ "$(sha256sum < "./$2" | cut -d' ' -f1)" = "$5" ] || exit 74"#,
    r#"[ -e "./$3" ] || [ -L "./$3" ] && exit 75"#,
    r#"chmod 0644 -- "./$2" || exit 73"#,
    r#"chown "$(stat -c %u:%g .)" "./$2" 2>/dev/null || true"#,
    r#"mv -n -- "./$2" "./$3" || exit 73"#,
    r#"[ -e "./$2" ] && exit 75"#,
    r#"exit 0"#,
);

const DISCARD: &str = pinned!(r#"rm -f -- "./$2" || exit 73"#);
