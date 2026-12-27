#!/bin/sh
set -eu
export PLIMSOLL_STARTUP=st
exec sh probes/st-gpio/run.sh "$PWD/probes/st-gpio-startup"
