# 0022: Book requests

## Decision

A signed-in person can ask for a book the server doesn't have: title, author, ebook or audiobook,
and an optional note. They see their own requests and can withdraw them. Administrators see all of
them with who asked, decline one with a reason, or mark it fulfilled, with or without a link to the
book in the library.

A request is only a record. Nothing is fetched because of one, and there is no connection to
download sites or indexers. Where a [source of free books](0019-content-sources.md) with the
requested format is on, an administrator can open **Add books** with the title already searched
for. The source receives the title, as for any search, and nothing about the request or the person.

## No permission

Accounts need no permission to ask. The permissions that exist guard what costs the server or
reaches outside it: downloading, editing, subscribing to podcasts, adding books. A request does
neither; it is a few lines of text that an administrator may ignore or decline. A permission that
is off by default would mostly stop the people the feature is for.

## Bounds

- 20 requests waiting for each person, counted and inserted in one statement
- title and author 200 characters, note 1000, reason 500; longer text is refused, not cut
- the same title, author and format can't be waiting twice for one person
- lists come 50 at a time

Withdrawing or clearing a request deletes it, so asking and withdrawing in a loop stores nothing.
Answered requests add up only as fast as administrators answer. Asking and withdrawing are not
written to the audit log, which would otherwise grow without limit; answers are.

## Linking a book

A request can be linked only to a book that has an edition in the requested format and is in a
library the requester can see, so an answer never names a book they are not meant to know about.
This is checked again whenever the request is shown: if their access is taken away later, the link
disappears for them. Merging the linked book into another moves the link; if the book is removed,
the request stays fulfilled without one.

## Hearing back

The Requests button shows how many answers to your own requests you haven't looked at, and the
page marks them as new. An answer counts as seen once it has been shown, and the page says which
ones it showed, so one that arrives meanwhile is still news. Answering your own request is not.
Answers given before this was added don't count.

The count is asked for as you move between pages, as the administrators' count of waiting requests
is. There is nothing sent by email or to a phone, which would need addresses and a service to send
through.

## Left out

Notifications outside the web app, reopening or editing an answered request, several people supporting one request,
and filling requests automatically.
