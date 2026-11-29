import type { ClankyModule } from "../core";
import avatar from "./avatar";
import devtools from "./devtools";
import status from "./status";

/**
 * Alle modules van Clanky. Nieuwe functie? Maak src/modules/<id>/index.ts en zet hem hier.
 * Volgorde maakt niet uit: de kernel sorteert op `dependsOn`.
 */
export const modules: ClankyModule[] = [status, avatar];

/** Alleen tijdens ontwikkeling. */
export const devModules: ClankyModule[] = [devtools];
