#!/usr/bin/env node
'use strict';
if (!process.env.ENO_EDITION && 'wasm' !== 'auto') process.env.ENO_EDITION = 'wasm';
require('./eno.js');
