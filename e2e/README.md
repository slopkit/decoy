# End-to-end Scenarios

This directory is a [SlopKit Hunt](https://gitlab.techtailors.net/slopkit/hunt) suite: Gherkin Scenarios that check what a person or a client of this project sees, run against a real environment.

| Piece | Where |
|---|---|
| Features and Scenarios | `features/*.feature` |
| Step definitions (`@slopkit/hunt`) | `steps/**/*.ts` |
| Hunt configuration | `hunt.toml` |

The suite starts empty. The agency tester adds the Scenario for each change a person or client can observe, on that change's merge request; people add them the same way.

## The environment under test

Steps read the base URL of the environment from `HUNT_BASE_URL`: a merge request's preview in an agency run, production, or a local dev server. Never hardcode it in a Step. When the project has no URL (a CLI or a library), Steps run the build from this checkout; say how here.

When Steps need anything else (a token, a seeded account, an agent the environment must have), name the variable here and say where it comes from, for example a job artifact of the preview deploy. Never commit a secret.

## Run it

```console
$ npm ci                      # or: mkdir -p node_modules/@slopkit && ln -s "$HUNT_SDK" node_modules/@slopkit/hunt
$ HUNT_BASE_URL=https://… hunt run
```

`hunt explore "Given …"` tries a Step before you write a Scenario. `hunt run` writes screenshots and other run artifacts under `.hunt/runs/`, which is not committed; `__snapshots__/*.snap` files are, once you have read them.
