# The slides eval (#1607)

Ten requests for slides (`tasks.jsonl`) on two small tables (`data/`), to see
whether the skill `anofox-visualization-slides` makes an agent's decks better.
`scripts/slides-eval.mjs` gives each request to an agent with the `dashboard`
CLI and a folder of skills, and scores the `deck.md` it writes without a model:

- **check**: `dashboard --check --strict` passes
- **warnings**: `--layout` has none (a chart that stays a picture is fine)
- **missing**: the exhibit the request needs is there (`must`)
- **wrong**: the numbers computed from the data (`truth`) are in the text people read
- **size**: slides, editable charts and speaker notes within the task's limits

```sh
node scripts/slides-eval.mjs --dry                     # the tasks only; free (CI runs this)
DASHBOARD=target/debug/dashboard node scripts/slides-eval.mjs --grade DIR   # score DIR/<id>/deck.md; free
node scripts/slides-eval.mjs --out DIR --yes           # asks an agent ten times: costs money
```

Compare two versions of the skill with two runs, `--skills` pointing at each;
three repeats each, since one run varies. The score says nothing about whether
a heading is a good finding or a slide is nice to look at: read the decks too.
No live run has been made yet.
