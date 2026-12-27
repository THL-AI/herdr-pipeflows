#!/bin/sh
# Makes what install.sh fetches from a release: pack.sh BINARY ARCHIVE. The name of the archive is pipeflows-<uname -s>-<uname -m>.tar.gz.
set -e
here=$(cd "$(dirname "$0")" && pwd)
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
cp "$1" "$folder/pipeflows"
cp -R "$here/install.sh" "$here/panel" "$here/skills" "$folder"
tar czf "$2" -C "$folder" pipeflows install.sh panel skills
