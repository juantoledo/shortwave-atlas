// Day and night on the globe, in its shader: the night side darkens, the city lights come on and
// a faint grey line marks the terminator (warm at dusk, cool at dawn), all from the sun's
// direction. Moving the sun costs one uniform; the texture is never redrawn.
//
// The base texture (`material.map`, sRGB) is taken back to sRGB values to be composited, so the
// result matches what the canvas once drew: the shade at the look's `alpha` over the base, then the
// lights added ('lighter'). The numbers are shade.ts's, which the flat map draws with too.

import { Vector3, type MeshPhongMaterial, type Texture } from 'three';
import type { Vec3 } from './geo';
import { LIT_EDGES, NIGHT_EDGES, TWILIGHT_W, type NightLook } from './shade';

const f = (x: number) => x.toFixed(6);
const vec3 = (v: Vec3) => `vec3(${v.map(f).join(', ')})`;

const PARS = /* glsl */ `
uniform vec3 uSun;
uniform sampler2D uLights;
uniform float uTwilight;
`;

// After <map_fragment>: the map is equirectangular (u: -180..180 east, v: -90..90 north).
const body = (look: NightLook) => /* glsl */ `
#ifdef USE_MAP
{
  float lat = (vMapUv.y - 0.5) * PI, lon = vMapUv.x * PI2 - PI;
  vec3 p = vec3(cos(lat) * cos(lon), cos(lat) * sin(lon), sin(lat));
  float cz = dot(p, uSun); // cosine of the solar zenith angle
  float night = 1.0 - smoothstep(${f(NIGHT_EDGES[0])}, ${f(NIGHT_EDGES[1])}, cz);
  // lights come on a bit later than dusk falls
  float lit = 1.0 - smoothstep(${f(LIT_EDGES[0])}, ${f(LIT_EDGES[1])}, cz);
  vec3 c = sRGBTransferOETF(vec4(diffuseColor.rgb, 1.0)).rgb;
  c = mix(c, ${vec3(look.rgb)}, night * ${f(look.alpha)});
  // the sun to the west: it has set here
  vec3 east = vec3(-sin(lon), cos(lon), 0.0);
  c = mix(c, dot(uSun, east) < 0.0 ? ${vec3(look.dusk)} : ${vec3(look.dawn)}, uTwilight * exp(-(cz * cz) / ${f(TWILIGHT_W ** 2)}));
  c = min(c + texture2D(uLights, vMapUv).rgb * lit * ${f(look.lights)}, 1.0);
  diffuseColor.rgb = sRGBTransferEOTF(vec4(c, 1.0)).rgb;
}
#endif
`;

export interface Night {
  /** Point the sun along `v` (a unit vector, `toVec`'s frame). */
  setSun(v: Vec3): void;
  dispose(): void;
}

/** Shade `material` (the globe's, with its base `map`) for day and night; `lights` is the city
 *  lights layer, sampled as is (no colour space); `look`: the theme's night. */
export function applyNight(material: MeshPhongMaterial, lights: Texture, look: NightLook): Night {
  const uniforms = {
    uSun: { value: new Vector3(1, 0, 0) },
    uLights: { value: lights },
    uTwilight: { value: look.twilight },
  };
  material.onBeforeCompile = (shader) => {
    Object.assign(shader.uniforms, uniforms);
    shader.fragmentShader = shader.fragmentShader
      .replace('#include <common>', `#include <common>\n${PARS}`)
      .replace('#include <map_fragment>', `#include <map_fragment>\n${body(look)}`);
  };
  material.customProgramCacheKey = () => 'atlas-night' + JSON.stringify(look);
  material.needsUpdate = true;
  return {
    setSun: (v) => uniforms.uSun.value.set(v[0], v[1], v[2]),
    dispose: () => lights.dispose(),
  };
}
