# RFCs

An RFC, in [`rfc/`](https://github.com/jmoo/drawbar/tree/master/rfc), records a
decision that is hard to reverse, crosses crates, or has real alternatives worth keeping. Anything else is an issue or a pull request.

1. Copy [`rfc/0000-template.md`](https://github.com/jmoo/drawbar/blob/master/rfc/0000-template.md)
   and open a pull request with the `rfc` label.
2. Name the file `rfc/NNNN-short-title.md`, after the pull request's number padded to four
   digits, and fill in the header. A number never changes and is never reused.
3. Discuss it on the pull request. The maintainer decides: merged is accepted, closed is
   rejected or withdrawn, and the closing comment says which.
4. Cite it in the titles of the issues and pull requests that implement it, such as
   `feat: rfc-0268 …`. Code and comments do not cite RFC numbers.

An RFC carries its own evidence. It may state aggregate facts measured on the private
corpus. Specimens, their paths and anything proprietary stay out.

A merged RFC is not edited, except that the pull request superseding it adds
`Superseded by RFC-NNNN` under its title. The code and `docs/` describe the current state,
and the tracking issue how far the RFC is implemented.
