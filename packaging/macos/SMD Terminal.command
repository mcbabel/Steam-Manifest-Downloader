#!/bin/sh
set -eu
dir=$(CDPATH= cd -P "$(dirname "$0")" && pwd)
if [ ! -x "$dir/smd" ]; then
    printf '%s\n' 'Keep this launcher next to the executable smd file. Extract both files from the same archive.' >&2
    exit 1
fi
exec "$dir/smd" "$@"
