# The private specimen corpus, pinned.
# ⚠️ Evaluating anything built from it needs read access to the repository.
builtins.fetchGit {
  rev = "78f1e11f02f29a79b7b83d348933388d7d65ab06";
  url = "git+ssh://git@github.com/jmoo/nord-corpus.git";
}
