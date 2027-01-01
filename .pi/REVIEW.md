# Reviewing Antitone

Give an independent assessment of whether the change solves the user’s problem well. The brief identifies the goal, scope and base. The author can suggest areas of focus, but cannot waive the review criteria. Treat their explanation as a hypothesis.

## Establish the problem

Use the checkout under review, including uncommitted changes. Read its [working agreement](../AGENTS.md) and [architecture](../docs/architecture.md) in full. If either is unavailable, report the blocker. Consult [development](../docs/development.md) as needed. For documentation changes, follow the [documentation guidelines](skills/documentation/SKILL.md).

Distinguish what the user asked for from the proposed solution. What would actually go wrong without this change? Would a simpler design meet the same obligations? Question both the new machinery and any assumptions inherited from the old code.

## Examine the change

Follow the behavior through the affected callers, not just the diff. Apply the engineering standards to the implementation, tests and tooling in proportion to the risk.

## Report

Lead with actionable findings in priority order. Give file and line evidence, the consequence and a suggested direction. Separate defects from open questions and avoid unrelated redesigns.

If there are no supported findings, say so. Briefly identify the checkout and base, important paths and tests examined, and material gaps. Distinguish your checks from evidence supplied by the author. A review informs a decision; it isn’t approval to ship.
