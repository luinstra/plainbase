#!/bin/sh
printf 'fsmonitor %s %s\n' "$1" "$2" >> "$HOME/fsmonitor-receipt"
printf 'plainbase-token\0/\0'
