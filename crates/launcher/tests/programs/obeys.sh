#!/bin/sh
# 起きたことを書き、合図を受けたらそう書いて終わる。
trap 'echo stopped >> "$0.log"; exit 0' TERM
echo "started $$" >> "$0.log"
# 試験が落ちて起動役だけが落とされても、置き場が消えたら終わる。
while [ -e "$0" ]; do sleep 0.05; done
