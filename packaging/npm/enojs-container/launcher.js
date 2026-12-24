#!/usr/bin/env node
'use strict';
if (!process.env.ENO_EDITION && 'core-container' !== 'auto') process.env.ENO_EDITION = 'core-container';
require('./eno.js');
