// Critical's own CI: build the images on the Linux build agent and deploy to critical-dev.
//
//   cr1t pipelines -p critical run deploy SHIP --follow     build + deploy
//   cr1t pipelines -p critical run deploy VERIFY --follow   check the rollout afterwards
//
// Project secrets used (every project secret reaches every shell call, masked):
//   DOCKERHUB_PASSWORD  value           -> Docker Hub access token for DOCKERHUB_LOGIN (push to grekodocker/*)
//   KUBE_TOKEN          value           -> token of SA critical-dev/critical-deployer (namespace-scoped)
//   KUBE_CA             value, as file  -> path to the cluster CA certificate
//
// The deploy replaces the API pod that runs this pipeline, and a starting backend fails every
// run it finds still running. So `deploy` ends right after `helm upgrade` is accepted (no
// --wait), before the new pod is up, and the rollout is checked by a separate VERIFY run.
//
// Shell text below uses $VAR, never ${VAR}: `${` inside a JS template literal is interpolation.

const BUILDER = "01M8FA5JP53HTEEPP49ZK827G8" // Linux build box (amd64, docker buildx, helm, kubectl)

env({
  KUBE_SERVER: "https://188.245.76.190:6443",
  NS: "critical-dev",
  DOCKERHUB_LOGIN: "grekodocker", // not secret; masking it would hide every image name in logs
  RELEASE: "critical",
  API_IMAGE: "grekodocker/cr1t-api",
  FRONT_IMAGE: "grekodocker/cr1t-frontend",
  PUBLIC_URL: "https://critical-dev.alexgr.space",
  API_URL: "https://api.critical-dev.alexgr.space",
})

const KUBECONFIG = `
export KUBECONFIG="$PWD/.kubeconfig"
kubectl config set-cluster k3s --server="$KUBE_SERVER" --certificate-authority="$KUBE_CA" --embed-certs >/dev/null
kubectl config set-credentials deployer --token="$KUBE_TOKEN" >/dev/null
kubectl config set-context k3s --cluster=k3s --user=deployer --namespace="$NS" >/dev/null
kubectl config use-context k3s >/dev/null
echo "kube identity: $(kubectl auth whoami -o jsonpath='{.status.userInfo.username}')"
`

function build() {
  require_cred("DOCKERHUB_PASSWORD")
  checkout()
  bash(`
TAG=$(git rev-parse --short=7 HEAD)
echo "== $TAG: $GIT_COMMIT_MESSAGE"
export DOCKER_CONFIG="$PWD/.docker"
mkdir -p "$DOCKER_CONFIG"
trap 'docker logout >/dev/null 2>&1 || true; rm -rf "$DOCKER_CONFIG"' EXIT
printf '%s' "$DOCKERHUB_PASSWORD" | docker login -u "$DOCKERHUB_LOGIN" --password-stdin >/dev/null

push() {  # image dockerfile context; full build log only on failure
  echo "== build + push $1:$TAG"
  docker buildx build --progress=plain --platform linux/amd64 -t "$1:$TAG" -f "$2" --push "$3" > build.log 2>&1 \\
    || { tail -60 build.log; exit 1; }
  grep -E "Finished|built in|naming to" build.log | tail -3
}
push "$API_IMAGE" backend/Dockerfile .
push "$FRONT_IMAGE" frontend/Dockerfile frontend
`, { runner: BUILDER, timeout: 3600 })
}

function deploy() {
  require_cred("KUBE_TOKEN")
  require_cred("KUBE_CA")
  checkout()
  bash(KUBECONFIG + `
TAG=$(git rev-parse --short=7 HEAD)
for img in "$API_IMAGE" "$FRONT_IMAGE"; do
  docker buildx imagetools inspect "$img:$TAG" >/dev/null || { echo "missing image $img:$TAG (run SHIP, not deploy alone)"; exit 1; }
done
helm lint dist/helm/critical -f dist/helm/values-dev.yaml --quiet
echo "== helm upgrade $RELEASE -> $NS @ $TAG"
helm upgrade --install "$RELEASE" dist/helm/critical -n "$NS" -f dist/helm/values-dev.yaml \\
  --set api.image.tag="$TAG" --set frontend.image.tag="$TAG"
echo "Rollout started. The API restarts now; check it with: cr1t pipelines -p critical run deploy VERIFY --follow"
`, { runner: BUILDER, timeout: 600 })
}

function verify() {
  require_cred("KUBE_TOKEN")
  require_cred("KUBE_CA")
  bash(KUBECONFIG + `
kubectl rollout status deployment/$RELEASE-api --timeout=5m
kubectl rollout status deployment/$RELEASE-frontend --timeout=5m
helm status "$RELEASE" | sed -n '1,6p'
kubectl get pods -o wide | awk '{print $1, $2, $3, $7}'
kubectl get deploy "$RELEASE-api" -o jsonpath='api image: {.spec.template.spec.containers[0].image}{"\\n"}'
echo "api /health: $(curl -sf -m 10 "$API_URL/health")"
echo "frontend: HTTP $(curl -s -o /dev/null -w '%{http_code}' -m 10 "$PUBLIC_URL/")"
curl -sf -m 10 "$API_URL/health" >/dev/null
`, { runner: BUILDER, timeout: 600 })
}

SHIP = [build, deploy]
BUILD = [build]
VERIFY = [verify]
