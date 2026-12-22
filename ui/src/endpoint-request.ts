import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { array, field, object, ready } from './resources'

// Standard KServe exposes the predictor on the in-cluster service DNS name.
// The endpoint carries a pinned InferenceService reference, not a public URL.
// Only insert DNS labels into the copyable example.
const label = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/

export function endpointRequest(endpoint: Resource, mode?: unknown) {
  const { status, spec, name, namespace } = endpoint
  const service = object(status?.inferenceServiceRef)
  if (
    !ready(endpoint) ||
    spec?.deploymentMode !== 'Standard' ||
    !status?.desiredRevisionDigest ||
    status.availableRevisionDigest !== status.desiredRevisionDigest ||
    service.kind !== 'InferenceService' ||
    !service.uid ||
    typeof service.name !== 'string' ||
    !label.test(service.name + '-predictor') ||
    !label.test(name) ||
    !label.test(namespace)
  )
    return

  const model = `http://${service.name}-predictor.${namespace}.svc/v2/models/${name}`
  const aliases = array(field(spec, 'requestContext.tables'))
    .map((table) => field(table, 'alias'))
    .filter((v): v is string => typeof v === 'string' && /^[a-z0-9_-]{1,63}$/.test(v))
  const temporal = mode !== 'Static'
  // Standalone views may lack the query. The live metadata determines the
  // actual inputs, their order and the key type (INT64 or BYTES).
  const values = ['values = {"entity_id": "<entity ID>"}']
  if (temporal) values.push('values["timestamp_ns"] = "<Unix nanoseconds>"')
  if (aliases.length)
    values.push(`# values["context"] = json.dumps({"${aliases[0]}": [event_row]})`)
  const example = `import json
from urllib.request import Request, urlopen

model = "${model}"
${values.join('\n')}

with urlopen(model, timeout=30) as response:
    fields = json.load(response)["inputs"]

inputs = [
    {"name": f["name"], "datatype": f["datatype"], "shape": [1],
     "data": [values[f["name"]]]}
    for f in fields if f["name"] in values
]
body = json.dumps({"id": "example", "inputs": inputs}).encode()
request = Request(model + "/infer", body, {"Content-Type": "application/json"})
with urlopen(request, timeout=30) as response:
    print(json.load(response))`
  return { url: model + '/infer', aliases, temporal, example }
}
