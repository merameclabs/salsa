"""several-nodes.py's own tests: the scale-out's design and PLAN.md agree.

    python3 -m unittest discover -s checks/docs -p 'test_*.py'
"""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("several_nodes", HERE / "several-nodes.py")
assert spec is not None and spec.loader is not None
several_nodes = importlib.util.module_from_spec(spec)
spec.loader.exec_module(several_nodes)

D = several_nodes.DESIGN

# The design as it was: no "Several nodes", and §3 and §5 still planning replicas and connectors.
OLD_DESIGN = """\
# Reliability and scale

## 1. Surviving edge failures

## 2. Outage model

Resume is re-checked with control asynchronously.

## 3. Control fabric at scale

**Topology:** gateways are assigned to control replicas by consistent hashing.

## 4. Budgets, admission, fairness

## 5. Cells, regions, connectors, certificates

**Connectors:** per-session reverse data legs.

## 6. SLOs, observability, chaos
"""


def design(points: str | None = None) -> str:
    if points is None:
        points = "".join(
            f"{n}. **Point {n}.** What it says.\n   - *Built by:* a second node,\n     listed.\n\n"
            for n in range(1, 10)
        )
        points += "10. **Not planned here:**\n    - cells.\n\n    Nothing brings them.\n\n"
    return f"""\
# Reliability and scale

## Several nodes

**The ten points:**

{points}**The small deployment stays as it is.** `salsa-edge` is no item, and isn't read as one.

## 1. Surviving edge failures

## 2. Outage model

What was "control" is **the store and a node's
link to it**.

## 3. Control fabric at scale

**Superseded by "Several nodes".**

| What it planned | Where its purpose went |
|---|---|
| A bus | Gone |

## 4. Budgets, admission, fairness

## 5. Cells, regions, connectors, certificates

**Cells are superseded by "Several nodes"** (its point 10).

| What it planned | Where its purpose went |
|---|---|
| Cells | Not planned |

## 6. SLOs, observability, chaos
"""


PLAN = """\
# Salsa

**Deployment shapes** (`design/reliability-and-scale.md`, "Several nodes"):
- **All-in-one:** one node.

**Scale** (`design/reliability-and-scale.md`, "Several nodes"):
- **Nodes:** several.

### Phase 2: enterprise and scale

- **Scale and connectivity:**
  - several nodes on one store
    (`design/reliability-and-scale.md`, "Several nodes");
  - edge shards.

## 12. Glossary

| Term | Meaning |
|---|---|
| **node** | A whole `salsa serve` |
| **store** | The instance's one database |
| **relay** | The cluster's own link |
"""


def faults(design_text: str, plan_text: str = PLAN) -> list[str]:
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        (root / "docs/design").mkdir(parents=True)
        (root / D).write_text(design_text)
        (root / several_nodes.PLAN).write_text(plan_text)
        return several_nodes.faults(root)


class Design(unittest.TestCase):
    def test_the_design_before_the_scale_out_was_re_planned_fails(self):
        self.assertIn(f'{D}: its first section isn\'t "Several nodes"', faults(OLD_DESIGN))

    def test_the_design_passes(self):
        self.assertEqual(faults(design()), [])

    def test_a_renumbered_section_fails(self):
        found = faults(design().replace("## 4. Budgets", "## 7. Budgets"))
        self.assertTrue(any("aren't §1 to §6" in f for f in found), found)

    def test_a_missing_point_fails(self):
        found = faults(design().replace("7. **Point 7.**", "**Point 7.**"))
        self.assertTrue(any("doesn't have points 1 to 10" in f for f in found), found)

    def test_a_point_that_doesnt_say_what_builds_it_fails(self):
        text = design().replace("3. **Point 3.** What it says.\n   - *Built by:* a second node,\n     listed.\n", "3. **Point 3.** What it says, a second node too.\n")
        self.assertEqual(faults(text), [f"{D}: point 3 doesn't say what builds it (a bullet `- *Built by:* …`)"])

    def test_a_bullet_with_a_lead_and_nothing_after_it_fails(self):
        text = design().replace("3. **Point 3.** What it says.\n   - *Built by:* a second node,\n     listed.\n", "3. **Point 3.** What it says.\n   - *Built by:*\n")
        self.assertEqual(faults(text), [f"{D}: point 3 doesn't say what builds it (a bullet `- *Built by:* …`)"])

    def test_the_old_sections_say_where_their_purpose_went(self):
        text = design().replace('**Superseded by "Several nodes".**', "**Topology:**").replace("| Cells | Not planned |\n", "").replace(
            "| What it planned | Where its purpose went |\n|---|---|\n\n", "\n"
        )
        self.assertEqual(
            faults(text),
            [f'{D}: §3 doesn\'t say it is superseded by "Several nodes"', f"{D}: §5 has no table of where each purpose went"],
        )

    def test_the_outage_model_in_the_old_terms_fails(self):
        text = design().replace("**the store and a node's\nlink to it**", "the control service")
        self.assertEqual(faults(text), [f'{D}: §2 doesn\'t say that "control" is the store and a node\'s link to it'])


class Plan(unittest.TestCase):
    def test_a_summary_that_doesnt_cite_the_design_fails(self):
        text = PLAN.replace('**Scale** (`design/reliability-and-scale.md`, "Several nodes"):', "**Scale:**")
        self.assertEqual(faults(design(), text), ['docs/PLAN.md: **Scale** doesn\'t cite "Several nodes"'])

    def test_phase_2_is_read_by_its_first_line(self):
        text = PLAN.replace("several nodes on one store\n    (`design/reliability-and-scale.md`, \"Several nodes\");", "HA control (Postgres plus a bus);").replace(
            "edge shards.", 'edge shards ("Several nodes").'
        )
        self.assertEqual(faults(design(), text), ['docs/PLAN.md: the first line of Phase 2 doesn\'t cite "Several nodes"'])

    def test_a_glossary_without_the_new_words_fails(self):
        text = PLAN.replace("| **relay** | The cluster's own link |\n", "")
        self.assertEqual(faults(design(), text), ["docs/PLAN.md: the glossary has no **relay**"])


class Repository(unittest.TestCase):
    def test_the_repositorys_docs_pass(self):
        self.assertEqual(several_nodes.faults(HERE.parents[1]), [])


if __name__ == "__main__":
    unittest.main()
