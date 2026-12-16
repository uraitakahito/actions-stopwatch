-- GitHub に聞く間を置くための表。起こし直しても、数と待ちが続く。時刻は UNIX のミリ秒。

-- 送った要求。いちばん長い窓より古い物は消す。
create table api_calls(
  id integer primary key,
  at integer not null
) strict;
create index api_calls_at on api_calls(at);

-- GitHub の答えで決まった待ち（1 行だけ）。
-- refusals: 待つ長さを言われずに、続けて断られた数。
create table api_hold(
  id       integer primary key check(id = 1),
  until    integer not null,
  reason   text not null,
  refusals integer not null
) strict;
