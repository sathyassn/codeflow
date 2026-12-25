# The report on links from open tasks to closed work

`scripts/record-links.py` lists sentences in open tasks that give live work to
a cancelled record, or to a decision that another one replaced or narrowed.
Use it when you plan or tidy records. Read each sentence before you change
anything: about one in four is a false alarm, and the list is not complete.

```text
python3 -B scripts/record-links.py
```

It writes no file, and no gate runs it. It exits 0 whatever it finds, and 2
when it finds no records to read.

A record is left out when it is not UTF-8, when its head block is missing or has
no closing `---`, when it has no record id, or when its status is not a plain
status word, for example because it stands in quotes. The report then starts
with `INCOMPLETE`, names each such file and the reason, and reads the rest.

## What it names

It names a sentence when all of these hold:

- the task holding it is open (`todo` or `blocked`)
- the record named is a cancelled task, epic or spec, or a decision that is
  `superseded` or has a `superseded_by`
- the words around the id give it work or wait for it, such as "TSK-1 owns",
  "moved to TSK-1", "depends on TSK-1" or "until TSK-1 lands"

It leaves a sentence out when the sentence says that something ended
("cancelled", "merged"), gives only the origin of a text ("was TSK-1", "from
TSK-1"), quotes older text, or stands in a paragraph that starts with
"Non-goals". It does not list sentences from epics, headings, code blocks or
comments.

## What it says about the closed record

| It prints | When |
|---|---|
| `successor: TSK-2` | the record's `- scope:` line says that the work went there: it starts with that record, or says "merged into" or "moves to" it |
| `named there, please check: TSK-2` | the `- scope:` line holds the id without saying so |
| `successor: none named` | the record names no place for its work |
| `replaced by ADR-0006` | the decision's status is `superseded` |
| `still accepted; its superseded_by names ADR-0058, please check which part still holds` | the decision was given a successor and kept its status, as one that is only narrowed does |

## How often it errs

Measured on 2026-12-24, on the records as repaired in the change that added the
script. Every count is in sentences. One reader labelled them by hand, and no
second reader checked the labels.

| Question | Measured | Share |
|---|---|---|
| How many of the sentences it names are false alarms? | 36 of 155, all of them read | 23% |
| How many of the sentences it leaves out, though they hold the id of a closed record, should be in the list? | 9 of a random 80 | 11% |

- **The second row is a sample.** 80 sentences were drawn at random from the
  1,948 left out at the time. It shows that the report misses links. It does
  not say what share of all stale links the report finds.
- **It names all 13 links that an outside reader had confirmed as misleading,**
  on the texts before their repair. That is not a hit rate, because the rules
  were written with those 13 links in view. The false alarm share is flattered
  in the same way: some rules were added after reading this same list.
- **What counts as a false alarm:** the sentence tells history, quotes older
  text or says itself that the work moved, so a reader is not sent to closed
  work. A line counts as right even when another line of the same task explains
  the move.

The false alarms, as task and line:

TSK-1037:148, TSK-1046:206, TSK-1046:217, TSK-1053:229, TSK-1098:324,
TSK-1102:20, TSK-1102:244, TSK-1105:142, TSK-1111:39, TSK-1176:106,
TSK-1178:29, TSK-1178:87, TSK-1185:20, TSK-1302:21, TSK-1351:39, TSK-1377:64,
TSK-1398:58, TSK-1406:52, TSK-1437:184, TSK-1440:120, TSK-1445:61,
TSK-1445:85, TSK-1452:91, TSK-1484:59, TSK-284:101, TSK-369:71, TSK-369:85
(both sentences are listed, one is false), TSK-369:93 (the same), TSK-369:120,
TSK-384:78, TSK-384:80, TSK-384:90, TSK-426:180, TSK-440:151, TSK-440:191,
TSK-445:91.

The misses in the sample, as task and line: TSK-324:86, TSK-1098:74,
TSK-1098:202, TSK-1098:309, TSK-1173:93, TSK-1178:52, TSK-1440:115,
TSK-1046:323, TSK-421:128. They use words the rules do not know, such as "they
are in", "written here by", "adopted under" and "shares a file with".

## Its tests

`scripts/test_record_links.py` keeps two real texts word for word: the sentence
in TSK-1179 that hands work to the cancelled TSK-1180, which must be named, and
the non-goal in TSK-1377, which must not. The same file compares
`docs/decision-map.md` with the decision files, so a new decision without a row
fails it.
