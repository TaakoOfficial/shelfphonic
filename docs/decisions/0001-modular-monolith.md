# 0001. One process, three crates

**Decision.** A single server binary. Storage and media parsing are separate crates;
everything else is a module of the server crate.

**Why.** Storage and media have real boundaries: neither needs the database, and both
are worth testing alone. Splitting auth, catalog and jobs into crates would add
interfaces with one caller each. They can be extracted when something needs them.

**Consequence.** Module boundaries inside the server rely on review, not the compiler.
