# Changelog

## [18.0.0](https://github.com/neeraip/hydra/compare/v17.0.2...v18.0.0) (2026-12-23)


### ⚠ BREAKING CHANGES

* **engine:** the public Rule struct has a new field, enabled. Code that builds a Rule must set it; true keeps the previous behaviour.
* **engine:** the public Rule struct has a new field, enabled. Code that builds a Rule must set it; true keeps the previous behaviour.
* **uds:** GwState::step takes a new vertex_supply argument before evap_pattern_factor, the most the receiving vertex can give up over the step in m3/s. ValidationKind has a new BadAquiferParameters variant, so an exhaustive match on it needs another arm.

### What's New

* **engine:** obey DISABLED rules and match EPANET rule timing ([#224](https://github.com/neeraip/hydra/issues/224)) ([5c8b3ac](https://github.com/neeraip/hydra/commit/5c8b3aca5166017f22a4e1818acefce5d19a82d2))
* **interop-swmm:** open a model with all its auxiliary files ([#199](https://github.com/neeraip/hydra/issues/199)) ([365fc1c](https://github.com/neeraip/hydra/commit/365fc1c00295c488b4f819f5361a06a8b581da32))


### Bug Fixes

* **cli:** refuse a report on another model's results ([#219](https://github.com/neeraip/hydra/issues/219)) ([94c75fe](https://github.com/neeraip/hydra/commit/94c75fe1c128e9c63aad568d5419218d52e0fa33))
* **cli:** refuse output paths that clash with other files ([#201](https://github.com/neeraip/hydra/issues/201)) ([84aa554](https://github.com/neeraip/hydra/commit/84aa55439e15f5e7ccdd7d836f33968b5aa3ae27))
* **deps:** update dependencies past new security advisories ([#186](https://github.com/neeraip/hydra/issues/186)) ([5b0ab39](https://github.com/neeraip/hydra/commit/5b0ab39b2555a09ccd8ae969f468f028d2f0a39d))
* **engine-wds:** conserve tank mass and hold trace nodes at 100% ([#195](https://github.com/neeraip/hydra/issues/195)) ([2230284](https://github.com/neeraip/hydra/commit/2230284794a3e2e617dc1dbd82fce53d739ec1a5))
* **engine-wds:** resolve rule conflicts per link by priority ([#194](https://github.com/neeraip/hydra/issues/194)) ([62b9b89](https://github.com/neeraip/hydra/commit/62b9b89057f98e869b11c568600f4d4bca8d5370))
* **engine:** balance water and mass in tanks and stopped pipes ([#225](https://github.com/neeraip/hydra/issues/225)) ([fe46605](https://github.com/neeraip/hydra/commit/fe46605baedf8c6d3f89987331dc61e1b048ad3c))
* **engine:** report demand reliability in the right flow units ([#202](https://github.com/neeraip/hydra/issues/202)) ([c3ce1ad](https://github.com/neeraip/hydra/commit/c3ce1adb7857030663fcbb3ff338e68af53e6b2d))
* **gui:** refuse ids a saved model cannot give back ([#220](https://github.com/neeraip/hydra/issues/220)) ([2086f72](https://github.com/neeraip/hydra/commit/2086f72c40f899553dd59c2a868dbbc95e9595ab))
* **gui:** start new aquifers with usable values ([#206](https://github.com/neeraip/hydra/issues/206)) ([eba927c](https://github.com/neeraip/hydra/commit/eba927c5fbed1150f613f28f2443fd35000aeea1))
* **gui:** use m² for storage areas and hours for tidal curves ([#207](https://github.com/neeraip/hydra/issues/207)) ([033ab21](https://github.com/neeraip/hydra/commit/033ab21e080ca4416063b15fd9ed4606e6865318))
* **interop-epanet:** read EPANET lines as EPANET does ([#215](https://github.com/neeraip/hydra/issues/215)) ([abef7ac](https://github.com/neeraip/hydra/commit/abef7ac77cd2a0bd459549c3a6941d397fef001a))
* **interop-epanet:** write numbers that read back exactly ([#198](https://github.com/neeraip/hydra/issues/198)) ([4f8a5f4](https://github.com/neeraip/hydra/commit/4f8a5f4d548d0952c49f5a540379071b5a90e994))
* **interop-swmm:** write every imported value back in file units ([#197](https://github.com/neeraip/hydra/issues/197)) ([9616564](https://github.com/neeraip/hydra/commit/9616564dfa7daa6868f31e11e4a4d6f1b12bd176))
* **interop:** read reopened sections and stray bytes safely ([#196](https://github.com/neeraip/hydra/issues/196)) ([5745455](https://github.com/neeraip/hydra/commit/5745455ebb8196c653249fee23bf1bd8517b0476))
* **uds:** drain LID control measures as SWMM does ([#223](https://github.com/neeraip/hydra/issues/223)) ([999aab0](https://github.com/neeraip/hydra/commit/999aab0216838e383ae3054fae4c1c24e6d43a09))
* **uds:** keep date rules and monthly losses right ([#222](https://github.com/neeraip/hydra/issues/222)) ([90b1cc3](https://github.com/neeraip/hydra/commit/90b1cc3ddfe1b02ab7a3500430fcf9cc7581a483))
* **uds:** keep network results when 2D results cannot be written ([#211](https://github.com/neeraip/hydra/issues/211)) ([f1f3075](https://github.com/neeraip/hydra/commit/f1f3075817d93ce275eab2fb84b06b9a1e62fbc0))
* **uds:** refuse bad aquifers and bound groundwater withdrawal ([#191](https://github.com/neeraip/hydra/issues/191)) ([b26bf85](https://github.com/neeraip/hydra/commit/b26bf852ab3186fd94c9e176f3d53fbc617fad23))
* **uds:** refuse the remaining aquifer values SWMM refuses ([#210](https://github.com/neeraip/hydra/issues/210)) ([5442881](https://github.com/neeraip/hydra/commit/5442881b2bdabda00729c17d735158ecbf5ca53e))
* **uds:** stop runoff and storage losing or double-counting water ([#192](https://github.com/neeraip/hydra/issues/192)) ([3f2b34c](https://github.com/neeraip/hydra/commit/3f2b34c472a183b1a7f26f79ed266c968b40551e))


### Performance

* **interop-swmm:** read .out metadata through a buffer ([#217](https://github.com/neeraip/hydra/issues/217)) ([c918542](https://github.com/neeraip/hydra/commit/c918542fc70da8607707191e71b357b1ef51fddb))
* **uds:** replace linear lookups in long and large runs ([#193](https://github.com/neeraip/hydra/issues/193)) ([4572dc4](https://github.com/neeraip/hydra/commit/4572dc4e8059339359ba3e29f4aae0fdf0fbfaf9))

## [17.0.2](https://github.com/neeraip/hydra/compare/v17.0.1...v17.0.2) (2026-11-09)


### Bug Fixes

* **deps:** update dependencies past new security advisories ([#154](https://github.com/neeraip/hydra/issues/154)) ([291c6ce](https://github.com/neeraip/hydra/commit/291c6cebd833ad5327c3f43ffa85371cc3091222))
* **wds:** run the tank corrector under the interval's own link statuses ([#165](https://github.com/neeraip/hydra/issues/165)) ([64fc8e7](https://github.com/neeraip/hydra/commit/64fc8e7c566ae70c60949e0363dd6d3bf78d7561))


### Performance

* **wds:** close most of the speed gap to EPANET ([#156](https://github.com/neeraip/hydra/issues/156)) ([49c0cb2](https://github.com/neeraip/hydra/commit/49c0cb270b2a1bfed1d5efc1261c6fe22fd9304b))
