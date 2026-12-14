#!/bin/sh
sub=""
skip=0
for arg in "$@"; do
    if [ "$skip" -eq 1 ]; then skip=0; continue; fi
    case "$arg" in -C|-c) skip=1;; -*) ;; *) sub="$arg"; break;; esac
done
