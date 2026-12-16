#!/bin/sh
# 合図を受けても終わらない。
trap '' TERM
echo "started $$" >> "$0.log"
# 試験が落ちて起動役だけが落とされても、置き場が消えたら終わる。
while [ -e "$0" ]; do sleep 0.05; done
