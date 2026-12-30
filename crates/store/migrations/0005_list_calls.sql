-- 一覧が続けて取れなかった数を、欄に持たず、送った要求の記録から数える。

-- 一覧の回の終わりになった要求には、repo と、取れたか・取れなかったかの印を付ける。
-- repo: 回の一覧の repo。repo を外すと空になる（行は消さない。窓の中の要求を数えから落とさないため）。
-- listing: listed（その回で一覧を取り終えた）・failed（その回で一覧が取れなかった）。印の無い行と、repo の空の行は、印が無いと見る。
-- error: failed の訳。
alter table api_calls add column repo integer references repos(id) on delete set null;
alter table api_calls add column listing text check (listing in ('listed', 'failed'));
alter table api_calls add column error text;
-- 数え・止め・訳を repo ごとに引く。
create index api_calls_listing on api_calls(repo, listing, id) where repo is not null;
-- 1 時間で消す印の無い行を、残る印の行を読まずに引く。
create index api_calls_unmarked on api_calls(at) where repo is null;

-- 数と訳は、上の印から数える。今の数は引き継がない（送っていない要求の行は作れない）。
alter table repos drop column list_failures;
alter table repos drop column list_error;
