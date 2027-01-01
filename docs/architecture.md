# Architecture

> Express relationships in the program's structure instead of repeatedly maintaining them through procedure.

Correctness should follow naturally from the shape of the program, rather than from everyone remembering to coordinate things correctly. These principles guide design decisions. [Development](development.md) covers making and checking a change.

## Fundamentals

### Give responsibilities meaningful owners

Ownership should express responsibility, not merely where data happens to be stored. It should be clear who maintains a thing's guarantees, who may change it, and who is responsible for ending it.

Put related state, behavior and obligations together when they share a reason to exist. Give genuinely independent responsibilities independent ownership.

### Make lifetime dependencies structural

When something exists only on behalf of an owner, its usable lifetime should follow that owner. Beginning, transferring and ending ownership should naturally establish, transfer and release the corresponding obligations.

This is the RAII mentality beyond resource cleanup: ordinary program structure carries the lifecycle. Cleanup should follow ownership, rather than depend on every exit path remembering what to undo. Things with different lifetimes need an explicit relationship, rather than being kept alive together for convenience.

### Establish invariants by construction

Prefer representations and interfaces that naturally preserve valid relationships. Make invalid situations difficult to create instead of relying on repeated checks to detect them or repair them afterwards.

Validate uncertain inputs where they enter the program. Distinguish accepting data from being able to use it for a particular operation. Check the latter when it matters. Prefer attempting the operation to a separate preflight unless checking first avoids significant work or side effects.

Before adding a safeguard, name the failure it prevents. A fallback should still give a useful result without misrepresenting the photographer’s choices.

### Keep authority unambiguous

A fact should have a clear authoritative home. Derive what follows from it rather than maintaining several independent accounts that must stay synchronized.

Multiple representations can be useful, provided their meanings and relationship are explicit. The problem is competing authority or redundant bookkeeping, not copying data in itself.

### Enable local reasoning

A component should be understandable through its own responsibilities and contracts. Using or changing it should not require knowing all of its consumers, their internal state, or their cleanup obligations.

Good encapsulation lets someone safely ignore implementation details. Dependencies and effects should be apparent at the boundary rather than hidden in ambient state or distant conventions.

### Compose coherent behavior

Build larger behavior from parts with clear meanings and useful contracts. Boundaries should follow responsibilities and purpose, not merely technical stages or superficial similarities.

When an action naturally consists of a sequence, express that sequence coherently. Other parts of the program should not have to reconstruct where it was, what it meant, and how to resume it. Introduce independent coordination when there is genuine independence to represent.

### Prefer the least machinery that expresses the design

An abstraction earns its place by reducing what a reader must understand or coordinate. More types, layers, indirection or genericity do not automatically produce better structure.

Prefer names that reveal intent and focused operations that explain the whole. Measure simplicity by the number of independent concepts and relationships, not just by line count or the amount of code moved behind an interface.

### Applying the principles

Use judgment, not maximal enforcement through types or a single architectural template. Ask:

- Does the structure tell us who is responsible, and for how long?
- Which guarantees follow from the representation, and which depend on discipline elsewhere?
- How much unrelated machinery must someone understand to change this part safely?
- Does an abstraction remove complexity, or merely relocate it?
