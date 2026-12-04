#!/usr/bin/env node
"use strict";

// `mn` is the short name for the same product and the same bundled binary.
// The launcher resolves `vendor/` from its own directory, so delegating here
// cannot drift from the long name.
require("./memnoth.js");
