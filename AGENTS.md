# Centre PC

Après la validation d’une modification par l’utilisateur, publie les fichiers validés dans un commit sur le dépôt GitHub configuré comme `origin`. Vérifie que le commit est présent sur la branche distante. Garde les modifications en cours hors du commit.

Lorsqu’une modification validée change l’application Windows, augmente la version dans `Cargo.toml`, synchronise `Cargo.lock`, puis publie le tag `vX.Y.Z` du commit validé. Vérifie que l’installateur `Centre-PC-Setup.exe` est téléchargeable dans GitHub Releases. Si le déclenchement par tag ne démarre pas, lance le workflow `Release Windows` avec le tag correspondant.
