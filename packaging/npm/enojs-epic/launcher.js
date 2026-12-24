#!/usr/bin/env node
'use strict';
if (!process.env.ENO_EDITION && 'epic' !== 'auto') process.env.ENO_EDITION = 'epic';
require('./eno.js');
