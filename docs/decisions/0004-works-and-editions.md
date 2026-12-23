# 0004. Editions are joined only by folder or by a person

**Decision.** The scanner puts two editions in one work only when they sit in the same
folder and nothing suggests they are different books. It never joins them because their
titles look alike. People can merge and split by hand, and a scan does not undo that.

**Why.** A false merge hides a book and, later, mixes its progress. A missed merge shows
two entries and takes one click to fix.

**Decision.** A work belongs to one library.

**Why.** Access is granted per library. A work spanning two would need rules for showing
half a book. Merging across libraries is refused.
