#!/bin/sh
case "$*" in
  *rev-parse*--verify*) echo 'fatal: detected dubious ownership in repository' >&2; exit 128 ;;
  *) exit 0 ;;
esac
