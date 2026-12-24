// Run after wasm-pack build --target nodejs.
function smoke({WasmMockEngine, validate_config}) {
  const config = JSON.stringify({
    version: 1, server: {}, defaults: {},
    routes: [{
      id: 'user', priority: 1, match_rule: { path: '/users/:id', body: {text:'yes'} },
      action: {type:'mock', response:{status:200, json_body:{id:'{{path.id}}'}}}
    }],
    unmatched: {action: {
      type:'forward', upstream:'https://example.org/base',
      request_transforms:[{type:'set_query', name:'added', value:'a b'}],
      response_transforms:[{type:'set_status',status:201}]
    }}
  });
  if (!JSON.parse(validate_config(config)).ok) throw Error('config');
  const engine = new WasmMockEngine(config);
  try {
    const decide = body => JSON.parse(engine.decide(JSON.stringify({
      path:'/users/42',method:'POST',headers:[],query:[['x','2']],body
    })));
    if (decide('yes').Mock.response.body.json.id !== '42') throw Error('template');
    const {plan} = decide({binary:'YWJj'}).Forward;
    if (plan.url !== 'https://example.org/base/users/42?added=a+b&x=2') throw Error(plan.url);
    const response = JSON.parse(engine.transform_response(JSON.stringify(plan.context),
      JSON.stringify({status:200,headers:[],body:'empty'})));
    if (response.status !== 201) throw Error('response');
  } finally { engine.free(); }
}
module.exports = smoke;
if (require.main === module) smoke(require(process.argv[2] || './pkg/mock_wasm.js'));
