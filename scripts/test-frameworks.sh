#!/bin/bash
# Comprehensive framework testing script for Eno runtime
# Tests major JavaScript frameworks for compatibility

set -e

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

RESULTS_FILE="framework-test-results.json"
ERRORS_FILE="framework-errors.log"

echo "{\"timestamp\": \"$(date -u +%Y-%m-%dT%H:%M:%SZ)\", \"results\": []}" > "$RESULTS_FILE"

log_result() {
    local framework=$1
    local test_type=$2
    local status=$3
    local error_msg=$4
    local duration=$5
    
    # Append to JSON results
    local temp=$(mktemp)
    jq ".results += [{\"framework\": \"$framework\", \"test\": \"$test_type\", \"status\": \"$status\", \"error\": \"$error_msg\", \"duration_seconds\": $duration}]" "$RESULTS_FILE" > "$temp"
    mv "$temp" "$RESULTS_FILE"
    
    # Print to console
    if [ "$status" = "pass" ]; then
        echo -e "${GREEN}✓${NC} $framework - $test_type (${duration}s)"
    elif [ "$status" = "skip" ]; then
        echo -e "${YELLOW}○${NC} $framework - $test_type (skipped)"
    else
        echo -e "${RED}✗${NC} $framework - $test_type (${duration}s)"
        echo "  Error: $error_msg"
    fi
}

test_framework() {
    local framework=$1
    local project_dir="test-$framework-$$"
    
    echo ""
    echo "================================"
    echo "Testing: $framework"
    echo "================================"
    
    # Test 1: Project creation
    local start_time=$(date +%s)
    if ../target/release/eno create "$framework" "$project_dir" 2>&1 | tee -a "$ERRORS_FILE"; then
        local duration=$(($(date +%s) - start_time))
        log_result "$framework" "create" "pass" "" "$duration"
    else
        local duration=$(($(date +%s) - start_time))
        local error=$(tail -1 "$ERRORS_FILE")
        log_result "$framework" "create" "fail" "$error" "$duration"
        rm -rf "$project_dir"
        return 1
    fi
    
    cd "$project_dir"
    
    # Test 2: Dependency installation
    start_time=$(date +%s)
    if ../../target/release/eno install 2>&1 | tee -a "../$ERRORS_FILE"; then
        duration=$(($(date +%s) - start_time))
        log_result "$framework" "install" "pass" "" "$duration"
    else
        duration=$(($(date +%s) - start_time))
        error=$(tail -1 "../$ERRORS_FILE")
        log_result "$framework" "install" "fail" "$error" "$duration"
        cd ..
        rm -rf "$project_dir"
        return 1
    fi
    
    # Test 3: Dev server start (framework-specific)
    start_time=$(date +%s)
    case "$framework" in
        vanilla|typescript)
            # Simple execution test
            if timeout 5 ../../target/release/eno run dev 2>&1 | tee -a "../$ERRORS_FILE"; then
                duration=$(($(date +%s) - start_time))
                log_result "$framework" "execute" "pass" "" "$duration"
            else
                duration=$(($(date +%s) - start_time))
                error=$(tail -1 "../$ERRORS_FILE")
                log_result "$framework" "execute" "fail" "$error" "$duration"
            fi
            ;;
        vite|astro|next)
            # Start dev server in background
            ../../target/release/eno run dev > "../$framework-server.log" 2>&1 &
            local server_pid=$!
            
            # Wait for server to be ready (max 30s)
            local waited=0
            local server_ready=false
            while [ $waited -lt 30 ]; do
                if grep -q "localhost" "../$framework-server.log" 2>/dev/null; then
                    server_ready=true
                    break
                fi
                sleep 1
                waited=$((waited + 1))
            done
            
            duration=$(($(date +%s) - start_time))
            
            if [ "$server_ready" = true ]; then
                # Try to curl the server
                if curl -s http://localhost:3000 > /dev/null 2>&1 || \
                   curl -s http://localhost:4321 > /dev/null 2>&1 || \
                   curl -s http://localhost:5173 > /dev/null 2>&1; then
                    log_result "$framework" "dev-server" "pass" "" "$duration"
                else
                    log_result "$framework" "dev-server" "fail" "Server started but not responding" "$duration"
                fi
            else
                error=$(tail -5 "../$framework-server.log" | tr '\n' ' ')
                log_result "$framework" "dev-server" "fail" "$error" "$duration"
            fi
            
            kill $server_pid 2>/dev/null || true
            wait $server_pid 2>/dev/null || true
            ;;
        express|hono)
            # Start API server
            ../../target/release/eno run dev > "../$framework-server.log" 2>&1 &
            local server_pid=$!
            sleep 3
            
            duration=$(($(date +%s) - start_time))
            
            if curl -s http://localhost:3000 > /dev/null 2>&1; then
                local response=$(curl -s http://localhost:3000)
                if echo "$response" | grep -q "Eno"; then
                    log_result "$framework" "api-server" "pass" "" "$duration"
                else
                    log_result "$framework" "api-server" "fail" "Unexpected response" "$duration"
                fi
            else
                error=$(tail -5 "../$framework-server.log" | tr '\n' ' ')
                log_result "$framework" "api-server" "fail" "$error" "$duration"
            fi
            
            kill $server_pid 2>/dev/null || true
            wait $server_pid 2>/dev/null || true
            ;;
    esac
    
    cd ..
    rm -rf "$project_dir"
}

# Main execution
echo "Eno Framework Compatibility Test Suite"
echo "======================================="
echo ""

# Check eno binary exists
if [ ! -f "../target/release/eno" ]; then
    echo "Error: eno binary not found at ../target/release/eno"
    echo "Please build eno first: cargo build --release --bin eno"
    exit 1
fi

# Get eno version
echo "Eno version:"
../target/release/eno --version
echo ""

# Test frameworks in priority order
FRAMEWORKS=("vanilla" "typescript" "express" "vite" "astro" "next" "hono")

for fw in "${FRAMEWORKS[@]}"; do
    test_framework "$fw" || true
done

# Print summary
echo ""
echo "======================================="
echo "Test Summary"
echo "======================================="
cat "$RESULTS_FILE" | jq -r '.results[] | "\(.framework) - \(.test): \(.status)"'

# Count results
total=$(cat "$RESULTS_FILE" | jq '.results | length')
passed=$(cat "$RESULTS_FILE" | jq '[.results[] | select(.status == "pass")] | length')
failed=$(cat "$RESULTS_FILE" | jq '[.results[] | select(.status == "fail")] | length')

echo ""
echo "Total tests: $total"
echo -e "${GREEN}Passed: $passed${NC}"
echo -e "${RED}Failed: $failed${NC}"

# Save detailed error log
if [ -s "$ERRORS_FILE" ]; then
    echo ""
    echo "Detailed errors saved to: $ERRORS_FILE"
fi

# Exit with failure if any tests failed
if [ $failed -gt 0 ]; then
    exit 1
fi
