#!/bin/sh
yes stdoutline | head -n 50000
yes stderrline | head -n 50000 >&2
