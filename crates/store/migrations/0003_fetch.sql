-- 集めるための表。起こし直しても、途中から続ける。時刻は UNIX 秒。

-- listed_at: 一覧を、ここまで取り終わっている。next_list_at: 次に一覧を聞く時（空なら、すぐ）。
-- list_failures・list_error: 一覧が続けて取れなかった数と、その訳。
alter table repos add column listed_at integer;
alter table repos add column next_list_at integer;
alter table repos add column list_failures integer not null default 0;
alter table repos add column list_error text;

-- 取り消された訳。空なら、まだ聞いていない（取り消されていない job では、いつも空）。
alter table jobs add column cancel_reason text;

-- GitHub に後で聞く物。取れたら消す。あきらめた物は残し、2 度と聞かない。
-- kind: run（run のいちばん新しい試み）・attempt（試み 1 つ）・jobs（試みの job）・annotations（job の注記）。
-- number・job: kind に要らなければ 0。later: 1 なら、窓に余りがある時だけ聞く。tries: 続けてだめだった数。
-- refused_since: GitHub が、その物だけを断り続けている初めの時刻。長く続いたら、あきらめる。
create table fetch_queue(
  id     integer primary key,
  repo   integer not null references repos(id) on delete cascade,
  kind   text not null,
  run_id integer not null,
  number integer not null,
  job    integer not null,
  later  integer not null,
  due_at integer not null,
  state  text not null,
  tries  integer not null default 0,
  refused_since integer,
  error  text,
  unique(kind, run_id, number, job)
) strict;
create index fetch_queue_repo on fetch_queue(repo);
create index fetch_queue_due on fetch_queue(state, due_at);
-- 終わっていない試みを、一覧のたびに引く。
create index attempts_unfinished on attempts(repo, run_id) where ended_at is null;
