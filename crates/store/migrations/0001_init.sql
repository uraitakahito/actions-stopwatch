-- 測った run の表。時刻はみな UNIX 秒（GitHub の時刻は秒まで）。状態と終わり方は GitHub の語のまま。

-- 測る repo。GitHub は名の大文字と小文字を分けないので、ここでも分けない。
-- recorded_since: これより後の run は、みな残っている。集め始めていない repo は空。
create table repos(
  id             integer primary key,
  name           text not null collate nocase unique,
  recorded_since integer
) strict;

-- run の試み（流し直すたびに 1 行）。終わっていない試みも入る（ended_at が空）。
-- number: 試みの番号（1 から）。run_number: workflow ごとの run の通し番号。commit_title: commit の文の 1 行目。
create table attempts(
  run_id       integer not null,
  number       integer not null,
  repo         integer not null references repos(id) on delete cascade,
  run_number   integer not null,
  workflow     text not null,
  event        text not null,
  branch       text,
  commit_title text,
  status       text not null,
  conclusion   text,
  url          text not null,
  started_at   integer not null,
  updated_at   integer not null,
  ended_at     integer,
  primary key(run_id, number)
) strict, without rowid;
-- 期間に重なる試みを、repo をまたいで引く。
create index attempts_period on attempts(ended_at, started_at);

-- 試みごとの job。流し直した試みには、前の試みから引き継がれた job も並ぶ（数えないのは読む側）。
create table jobs(
  run_id       integer not null,
  attempt      integer not null,
  id           integer not null,
  name         text not null,
  status       text not null,
  conclusion   text,
  created_at   integer not null,
  started_at   integer,
  completed_at integer,
  -- 付いた runner の名。付かなかった job では null
  runner       text,
  primary key(run_id, attempt, id),
  foreign key(run_id, attempt) references attempts(run_id, number) on delete cascade
) strict, without rowid;

create table steps(
  run_id       integer not null,
  attempt      integer not null,
  job          integer not null,
  number       integer not null,
  name         text not null,
  status       text not null,
  conclusion   text,
  started_at   integer,
  completed_at integer,
  primary key(run_id, attempt, job, number),
  foreign key(run_id, attempt, job) references jobs(run_id, attempt, id) on delete cascade
) strict, without rowid;
