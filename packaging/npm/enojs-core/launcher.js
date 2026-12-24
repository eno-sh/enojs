#!/usr/bin/env node
'use strict';
if (!process.env.ENO_EDITION && 'core' !== 'auto') process.env.ENO_EDITION = 'core';
require('./eno.js');
