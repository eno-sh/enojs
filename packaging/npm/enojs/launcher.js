#!/usr/bin/env node
'use strict';
if (!process.env.ENO_EDITION && 'auto' !== 'auto') process.env.ENO_EDITION = 'auto';
require('./eno.js');
