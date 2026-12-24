#!/usr/bin/env node
'use strict';
if (!process.env.ENO_EDITION && 'core-ai' !== 'auto') process.env.ENO_EDITION = 'core-ai';
require('./eno.js');
