# 0005. No BookWarehouse connector

**Status.** Accepted; reopen only with the evidence described below.

**Context.** The specification asks for a first-class BookWarehouse provider, subject to
provider agreements and licensing rights, and for its API to be validated first.
Validation on 2026-12-22 found a documented REST API. It also found that the service
describes its own content sources as Anna's Archive and AudiobookBay:

- its [Swagger description](https://bookwarehouse.zenterprise.org/swagger/doc.json)
  lists "Anna's Archive downloads";
- its [monitoring](https://wiki-bookwarehouse.zenterprise.org/admin/monitoring/) and
  [acquisition](https://wiki-bookwarehouse.zenterprise.org/admin/audiobooks/acquisition/)
  pages describe searching Anna's Archive and AudiobookBay and fetching by torrent.

No publisher licensing statement or terms of service were found.

**Decision.** Do not build the connector, its settings panel, or requests routed to it.
The specification's own condition, authorized content, is not met. A named built-in
integration would also put the project and anyone hosting it commercially at legal risk.

**What is built instead.** Generic S3, WebDAV and authorized HTTP storage; OPDS catalog
import; and a content-provider interface with connectors for sources that have clear
rights, such as Project Gutenberg, Standard Ebooks and LibriVox. The request workflow
stays, backed by those and by manual fulfilment.

**Reopen if** the operator supplies written evidence that it licenses what it serves.
